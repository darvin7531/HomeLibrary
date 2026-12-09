use super::Db;
mod local;
mod draft;
mod freeze;
mod producer;
use crate::{Error,Result,history::*};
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

fn count(conn:&Connection)->Result<usize>{
    let n:i64=conn.query_row("SELECT count(*) FROM history_operation",[],|r|r.get(0))?;
    let n=usize::try_from(n).map_err(|_|Error::Integrity("invalid journal count".into()))?;
    if n>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("journal record capacity exceeded".into()));}
    Ok(n)
}

fn decoded(scope:Scope,origin:&[u8],seq:i64,record:&[u8],digest:&[u8])->Result<Operation>{
    let actual:[u8;32]=Sha256::digest(record).into();
    if actual.as_slice()!=digest{return Err(Error::Integrity("journal record digest mismatch".into()));}
    let op=decode_operation(scope,record).map_err(|e|Error::Integrity(format!("stored journal record: {e}")))?;
    if op.id.origin!=parse_uuid(origin)?||i64::try_from(op.id.seq).ok()!=Some(seq){
        return Err(Error::Integrity("journal record key mismatch".into()));
    }
    Ok(op)
}

// Both callers share the exact same bounded row validation. Typed consumers
// keep the already decoded operation instead of decoding canonical bytes twice.
fn read_records<T>(conn:&Connection,scope:Scope,mut map:impl FnMut(Vec<u8>,Operation)->T)->Result<Vec<T>>{
    let mut stmt=conn.prepare("SELECT origin,seq,record,digest FROM history_operation
        WHERE library=?1 AND epoch=?2 ORDER BY origin,seq LIMIT ?3")?;
    let mut rows=stmt.query(params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),(MAX_JOURNAL_RECORDS+1) as i64])?;
    let mut result=Vec::new();
    while let Some(row)=rows.next()?{
        if result.len()>=MAX_JOURNAL_RECORDS{return Err(Error::Integrity("journal record capacity exceeded".into()));}
        let origin:Vec<u8>=row.get(0)?;let seq:i64=row.get(1)?;
        let record:Vec<u8>=row.get(2)?;let digest:Vec<u8>=row.get(3)?;
        let op=decoded(scope,&origin,seq,&record,&digest)?;
        result.push(map(record,op));
    }
    Ok(result)
}

fn records(conn:&Connection,scope:Scope)->Result<Vec<Vec<u8>>>{
    read_records(conn,scope,|record,_|record)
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
        if !self.checked_scopes()?.iter().any(|s|s.scope==scope&&s.active){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        // Decode every input before starting the write transaction.
        let ops=input.iter().map(|bytes|decode_operation(scope,bytes)
            .map_err(|e|Error::Invalid(format!("history record: {e}")))).collect::<Result<Vec<_>>>()?;
        // A received record cannot claim our local origin or reserve a
        // sequence number. Local command receipts are the only authoring path.
        let local=Uuid::parse_str(&self.identity()?.origin_id)
            .map_err(|_|Error::Integrity("history requires UUID origin identity".into()))?;
        if local.is_nil(){return Err(Error::Integrity("nil local origin".into()));}
        if ops.iter().any(|op|op.id.origin==local){
            return Err(Error::Invalid("received record claims local origin".into()));
        }
        // Invalidate before any potential journal mutation, even on failure.
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut total=count(&tx)?;
        let mut receipt=JournalReceipt{inserted:0,duplicates:0};
        for (op,record) in ops.iter().zip(input){
            let lib=scope.library.as_bytes().as_slice();let epoch=scope.epoch.as_bytes().as_slice();
            let origin=op.id.origin.as_bytes().as_slice();let seq=op.id.seq as i64;
            let old:Option<(Vec<u8>,Vec<u8>)>=tx.query_row(
                "SELECT record,digest FROM history_operation WHERE library=?1 AND epoch=?2 AND origin=?3 AND seq=?4",
                params![lib,epoch,origin,seq],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((old,digest))=old{
                decoded(scope,origin,seq,&old,&digest)?;
                if old!=*record{return Err(Error::Integrity(format!("conflicting immutable journal operation {:?}",op.id)));}
                receipt.duplicates+=1;
            }else{
                if total>=MAX_JOURNAL_RECORDS{return Err(Error::Invalid("journal record capacity reached".into()));}
                let digest:[u8;32]=Sha256::digest(record).into();
                tx.execute("INSERT INTO history_operation(library,epoch,origin,seq,record,digest) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![lib,epoch,origin,seq,record,digest.as_slice()])?;
                total+=1;receipt.inserted+=1;
            }
        }
        tx.commit()?;
        Ok(receipt)
    }

    pub(crate) fn history_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{
        if !self.checked_scopes()?.iter().any(|s|s.scope==scope){
            return Err(Error::Invalid("unknown journal scope".into()));
        }
        count(&self.conn)?;
        records(&self.conn,scope)
    }

    pub(super) fn verify_history(&self)->Result<()>{
        let entries=self.checked_scopes()?;
        let total=count(&self.conn)?;
        let mut seen=0;
        for entry in entries{seen+=records(&self.conn,entry.scope)?.len();}
        if seen!=total{return Err(Error::Integrity("journal scope inventory mismatch".into()));}
        Ok(())
    }
}
