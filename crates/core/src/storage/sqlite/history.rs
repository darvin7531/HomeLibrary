use super::Db;
mod local;
mod draft;
mod freeze;
mod producer;
mod replay;
mod catalog_local;
mod budget;
mod recovery;
mod txt_bridge;
mod derived_index;
mod shadow;
mod retention;
mod archive_segment;
use crate::{Error,Result,history::*,mixed_journal::{MixedOperation, MixedReplay, decode_mixed, replay_mixed, MAX_MIXED_RECORD_BYTES}};
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use sha2::{Digest,Sha256};
use uuid::Uuid;

// One verified accepted run fact, not a cached mutable projection.
pub(super) struct DraftRunCache {
    scope:Scope,
    data_version:i64,
    fact:Operation,
}

fn parse_uuid(bytes:&[u8])->Result<Uuid>{
    let id=Uuid::from_slice(bytes).map_err(|_|Error::Integrity("invalid journal UUID".into()))?;
    if id.is_nil(){return Err(Error::Integrity("nil journal UUID".into()));}
    Ok(id)
}

fn scopes(conn:&Connection)->Result<Vec<JournalScope>>{
    let mut stmt=conn.prepare("SELECT library,epoch,active FROM history_scope ORDER BY library,epoch LIMIT ?1")?;
    let mut rows=stmt.query([(MAX_JOURNAL_SCOPES+1) as i64])?;
    let mut result=Vec::new();
    while let Some(row)=rows.next()?{
        if result.len()>=MAX_JOURNAL_SCOPES{return Err(Error::Integrity("journal scope capacity exceeded".into()));}
        let lib:Vec<u8>=row.get(0)?;let epoch:Vec<u8>=row.get(1)?;let active:i64=row.get(2)?;
        if !matches!(active,0|1){return Err(Error::Integrity("invalid journal scope state".into()));}
        result.push(JournalScope{scope:Scope{library:parse_uuid(&lib)?,epoch:parse_uuid(&epoch)?},active:active==1});
    }
    Ok(result)
}

// Bound all retained scopes, including archived records. All legacy
// history records fit under this additional aggregate ceiling.
const MAX_JOURNAL_BYTES:usize=64*1024*1024;
fn usage(conn:&Connection)->Result<(usize,usize)>{
    let (n,bytes):(i64,i64)=conn.query_row("SELECT count(*),coalesce(sum(length(record)),0) FROM history_operation",[],
        |r|Ok((r.get(0)?,r.get(1)?)))?;
    let n=usize::try_from(n).map_err(|_|Error::Integrity("invalid journal count".into()))?;
    let bytes=usize::try_from(bytes).map_err(|_|Error::Integrity("invalid journal byte count".into()))?;
    if n>MAX_JOURNAL_RECORDS||bytes>MAX_JOURNAL_BYTES{return Err(Error::Integrity("journal capacity exceeded".into()));}
    Ok((n,bytes))
}
fn check_room(total:usize,bytes:usize,additional:usize)->Result<()>{
    if total>=MAX_JOURNAL_RECORDS||additional>MAX_JOURNAL_BYTES.saturating_sub(bytes){
        return Err(Error::Invalid("journal capacity reached".into()));
    }
    Ok(())
}
fn decoded_mixed(scope:Scope,origin:&[u8],seq:i64,record:&[u8],digest:&[u8])->Result<MixedOperation>{
    if record.len()>MAX_MIXED_RECORD_BYTES{return Err(Error::Integrity("journal record size exceeded".into()));}
    let actual:[u8;32]=Sha256::digest(record).into();
    if actual.as_slice()!=digest{return Err(Error::Integrity("journal record digest mismatch".into()));}
    let op=decode_mixed(scope,record).map_err(|e|Error::Integrity(format!("stored journal record: {e}")))?;
    let id=op.id();
    if id.origin!=parse_uuid(origin)?||i64::try_from(id.seq).ok()!=Some(seq){
        return Err(Error::Integrity("journal record key mismatch".into()));
    }
    Ok(op)
}
fn require_history(op:MixedOperation)->Result<Operation>{
    match op {
        MixedOperation::History(op)=>Ok(op),
        MixedOperation::Catalog(_)=>Err(Error::Integrity("expected history record, found catalog record".into())),
    }
}
// Freeze receipt references must remain typed history facts.
fn decoded(scope:Scope,origin:&[u8],seq:i64,record:&[u8],digest:&[u8])->Result<Operation>{
    require_history(decoded_mixed(scope,origin,seq,record,digest)?)
}

// Both callers share the exact same bounded row validation. Typed consumers
// keep the already decoded operation instead of decoding canonical bytes twice.
fn read_records<T>(conn:&Connection,scope:Scope,mut map:impl FnMut(Vec<u8>,MixedOperation)->Result<T>)->Result<Vec<T>>{
    let mut stmt=conn.prepare("SELECT origin,seq,record,digest FROM history_operation
        WHERE library=?1 AND epoch=?2 ORDER BY origin,seq LIMIT ?3")?;
    let mut rows=stmt.query(params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),(MAX_JOURNAL_RECORDS+1) as i64])?;
    let mut result=Vec::new();
    let mut bytes=0usize;
    while let Some(row)=rows.next()?{
        if result.len()>=MAX_JOURNAL_RECORDS{return Err(Error::Integrity("journal record capacity exceeded".into()));}
        let origin:Vec<u8>=row.get(0)?;let seq:i64=row.get(1)?;
        let record:Vec<u8>=row.get(2)?;let digest:Vec<u8>=row.get(3)?;
        if record.len()>MAX_JOURNAL_BYTES.saturating_sub(bytes){return Err(Error::Integrity("journal byte capacity exceeded".into()));}
        bytes+=record.len();
        let op=decoded_mixed(scope,&origin,seq,&record,&digest)?;
        result.push(map(record,op)?);
    }
    Ok(result)
}

fn legacy_record(op:MixedOperation)->Result<Operation>{
    match op {
        MixedOperation::History(op)=>Ok(op),
        MixedOperation::Catalog(_)=>Err(Error::Invalid("mixed scope requires mixed journal API".into())),
    }
}
fn load_mixed(conn:&Connection,scope:Scope)->Result<Vec<MixedOperation>>{
    read_records(conn,scope,|_,op|Ok(op))
}

impl Db {
    fn checked_scopes(&self)->Result<Vec<JournalScope>>{
        let entries=scopes(&self.conn)?;
        let active:Vec<_>=entries.iter().filter(|s|s.active).collect();
        if active.len()>1{return Err(Error::Integrity("multiple active journal scopes".into()));}
        if let Some(s)=active.first(){
            let id=self.identity()?.library_id;
            if Uuid::parse_str(&id).ok()!=Some(s.scope.library){
                return Err(Error::Integrity("active journal scope does not match local library".into()));
            }
        }
        Ok(entries)
    }

    pub(crate) fn history_scopes(&self)->Result<Vec<JournalScope>>{self.checked_scopes()}

    pub(crate) fn init_history(&mut self)->Result<Scope>{
        let entries=self.checked_scopes()?;
        if let Some(active)=entries.iter().find(|s|s.active){return Ok(active.scope);}
        if entries.len()>=MAX_JOURNAL_SCOPES{return Err(Error::Invalid("journal scope capacity reached".into()));}
        let library=Uuid::parse_str(&self.identity()?.library_id)
            .map_err(|_|Error::Integrity("history requires UUID library identity".into()))?;
        if library.is_nil(){return Err(Error::Integrity("nil library identity".into()));}
        // No imported/archived scope is promoted or rewritten.
        let scope=Scope{library,epoch:Uuid::new_v4()};
        self.conn.execute("INSERT INTO history_scope(library,epoch,active) VALUES (?1,?2,1)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()])?;
        Ok(scope)
    }

    pub(crate) fn history_store(&mut self,scope:Scope,input:&[Vec<u8>])->Result<JournalReceipt>{
        check_batch(input)?;
        self.store_records(scope,input,false)
    }

    pub(crate) fn mixed_store(&mut self,scope:Scope,input:&[Vec<u8>])->Result<JournalReceipt>{
        crate::mixed_journal::check_mixed_batch(input)?;
        self.store_records(scope,input,true)
    }

    // One insertion path for both APIs. The legacy API keeps its narrower
    // format and size contract; the mixed API stores evidence, not acceptance.
    fn store_records(&mut self,scope:Scope,input:&[Vec<u8>],mixed:bool)->Result<JournalReceipt>{
        if !self.checked_scopes()?.iter().any(|s|s.scope==scope&&s.active){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        // Decode every input before starting the write transaction.
        let ids=input.iter().map(|bytes|{
            if mixed{
                decode_mixed(scope,bytes).map(|op|op.id())
                    .map_err(|e|Error::Invalid(format!("mixed record: {e}")))
            }else{
                decode_operation(scope,bytes).map(|op|op.id)
                    .map_err(|e|Error::Invalid(format!("history record: {e}")))
            }
        }).collect::<Result<Vec<_>>>()?;
        // A received record cannot claim our local origin or reserve a
        // sequence number. Local command receipts are the only authoring path.
        let local=Uuid::parse_str(&self.identity()?.origin_id)
            .map_err(|_|Error::Integrity("history requires UUID origin identity".into()))?;
        if local.is_nil(){return Err(Error::Integrity("nil local origin".into()));}
        if ids.iter().any(|id|id.origin==local){
            return Err(Error::Invalid("received record claims local origin".into()));
        }
        // Invalidate before any potential journal mutation, even on failure.
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut total,mut bytes)=usage(&tx)?;
        let mut receipt=JournalReceipt{inserted:0,duplicates:0};
        for (id,record) in ids.iter().zip(input){
            let lib=scope.library.as_bytes().as_slice();let epoch=scope.epoch.as_bytes().as_slice();
            let origin=id.origin.as_bytes().as_slice();let seq=id.seq as i64;
            let old:Option<(Vec<u8>,Vec<u8>)>=tx.query_row(
                "SELECT record,digest FROM history_operation WHERE library=?1 AND epoch=?2 AND origin=?3 AND seq=?4",
                params![lib,epoch,origin,seq],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((old,digest))=old{
                decoded_mixed(scope,origin,seq,&old,&digest)?;
                if old!=*record{return Err(Error::Integrity(format!("conflicting immutable journal operation {:?}",id)));}
                receipt.duplicates+=1;
            }else{
                check_room(total,bytes,record.len())?;
                let digest:[u8;32]=Sha256::digest(record).into();
                tx.execute("INSERT INTO history_operation(library,epoch,origin,seq,record,digest) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![lib,epoch,origin,seq,record,digest.as_slice()])?;
                total+=1;bytes+=record.len();receipt.inserted+=1;
            }
        }
        // Only new evidence consumes budget. A duplicate-only retry remains
        // possible for an older over-budget scope, without rewriting it.
        if receipt.inserted>0{budget::check_scope_budget(&tx,scope)?;}
        tx.commit()?;
        Ok(receipt)
    }

    fn check_read_scope(&self,scope:Scope)->Result<()>{
        if !self.checked_scopes()?.iter().any(|s|s.scope==scope){
            return Err(Error::Invalid("unknown journal scope".into()));
        }
        usage(&self.conn)?;
        Ok(())
    }
    pub(crate) fn history_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{
        self.check_read_scope(scope)?;
        read_records(&self.conn,scope,|record,op|{legacy_record(op)?;Ok(record)})
    }
    pub(crate) fn history_replay(&self,scope:Scope)->Result<Replay>{
        self.check_read_scope(scope)?;
        let ops=read_records(&self.conn,scope,|_,op|legacy_record(op))?;
        crate::history::replay(scope,ops).map_err(|e|Error::Integrity(format!("history replay: {e}")))
    }
    pub(crate) fn mixed_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{
        self.check_read_scope(scope)?;
        read_records(&self.conn,scope,|record,_|Ok(record))
    }
    pub(crate) fn mixed_replay(&self,scope:Scope)->Result<MixedReplay>{
        self.check_read_scope(scope)?;
        replay_mixed(scope,load_mixed(&self.conn,scope)?).map_err(|e|Error::Integrity(format!("mixed replay: {e}")))
    }
    pub(super) fn verify_history(&self,version:i64)->Result<()>{
        let entries=self.checked_scopes()?;
        let (total,_)=usage(&self.conn)?;
        let mut seen=0;
        for entry in entries{
            // Historical v6..v10 snapshots never supported HLC1.
            seen+=read_records(&self.conn,entry.scope,|_,op|{
                if version<11{require_history(op)?;}
                Ok(())
            })?.len();
        }
        if seen!=total{return Err(Error::Integrity("journal scope inventory mismatch".into()));}
        Ok(())
    }
}

#[cfg(test)]
mod capacity_tests{
    use super::*;
    #[test]
    fn retained_capacity_exact_boundaries(){
        assert!(check_room(MAX_JOURNAL_RECORDS-1,MAX_JOURNAL_BYTES-32,32).is_ok());
        assert!(check_room(MAX_JOURNAL_RECORDS-1,MAX_JOURNAL_BYTES-32,33).is_err());
        assert!(check_room(MAX_JOURNAL_RECORDS,0,1).is_err());
        assert!(check_room(0,MAX_JOURNAL_BYTES,1).is_err());
    }
}
