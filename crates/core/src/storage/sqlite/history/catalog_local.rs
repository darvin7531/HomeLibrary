use super::{usage,check_room,decoded_mixed,load_mixed,parse_uuid,
    local::{identity_uuid,local_prefix,next_sequence,insert_local}};
use crate::{Error,Result,catalog::{CatalogFact,LocalCatalogCommand,catalog_command_digest,prepare_event_from_complete_view},
    history::{Scope,OpId,MAX_JOURNAL_RECORDS},
    mixed_journal::{CatalogEnvelope,MixedOperation,CATALOG_ENVELOPE_SCHEMA,encode_mixed,replay_mixed}};
use crate::storage::sqlite::Db;
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use sha2::{Digest,Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

// Integrity checksum, not a MAC or a network authorization token.
pub(super) fn binding(scope:Scope,request:Uuid,command:&[u8],record:&[u8])->[u8;32]{
    let mut h=Sha256::new();
    h.update(b"HomeLibrary/catalog-receipt/v1");
    h.update(scope.library.as_bytes());h.update(scope.epoch.as_bytes());
    h.update(request.as_bytes());h.update(command);h.update(record);
    h.finalize().into()
}
fn verify_binding(scope:Scope,request:Uuid,command:&[u8],checksum:&[u8],record:&[u8])->Result<()>{
    if command.len()!=32||binding(scope,request,command,record).as_slice()!=checksum{
        return Err(Error::Integrity("catalog request binding mismatch".into()));
    }
    Ok(())
}
pub(super) fn retry(conn:&Connection,scope:Scope,origin:Uuid,request:Uuid,command:&[u8;32])->Result<Option<CatalogEnvelope>>{
    let row=conn.query_row("SELECT o.origin,o.seq,o.record,o.digest,c.command_digest,c.binding_digest
        FROM history_local_request r JOIN history_operation o USING(library,epoch,origin,seq)
        LEFT JOIN catalog_local_request c USING(library,epoch,request)
        WHERE r.library=?1 AND r.epoch=?2 AND r.request=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),request.as_bytes().as_slice()],
        |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,Vec<u8>>(3)?,
            r.get::<_,Option<Vec<u8>>>(4)?,r.get::<_,Option<Vec<u8>>>(5)?))).optional()?;
    let Some((old_origin,seq,record,digest,old_command,checksum))=row else{return Ok(None)};
    let MixedOperation::Catalog(op)=decoded_mixed(scope,&old_origin,seq,&record,&digest)? else{
        return Err(Error::Invalid("request already belongs to history or freeze".into()));
    };
    let (Some(old_command),Some(checksum))=(old_command,checksum) else{
        return Err(Error::Integrity("catalog receipt missing intent binding".into()));
    };
    verify_binding(scope,request,&old_command,&checksum,&record)?;
    if op.fact.id.origin!=origin||old_command.as_slice()!=command{
        return Err(Error::Invalid("catalog request ID reused with different intent".into()));
    }
    Ok(Some(op))
}
impl Db {
    pub(crate) fn catalog_append(&mut self,scope:Scope,request:Uuid,command:&LocalCatalogCommand)->Result<CatalogEnvelope>{
        self.catalog_append_observed(scope,request,command,|_,_|Ok(()))
    }

    pub(crate) fn catalog_append_observed(&mut self,scope:Scope,request:Uuid,command:&LocalCatalogCommand,
        observe:impl FnOnce(&CatalogEnvelope,bool)->Result<()>)->Result<CatalogEnvelope>{
        if request.is_nil(){return Err(Error::Invalid("nil local catalog request".into()));}
        let fingerprint=catalog_command_digest(scope,command)
            .map_err(|e|Error::Invalid(format!("catalog command: {e}")))?;
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        let origin=identity_uuid(&self.identity()?.origin_id)?;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Exact successful retry precedes any current-state or capacity check.
        if let Some(old)=retry(&tx,scope,origin,request,&fingerprint)?{observe(&old,false)?;return Ok(old);}
        let (total,bytes)=usage(&tx)?;check_room(total,bytes,0)?;
        let last=local_prefix(&tx,scope,origin)?;
        let state=replay_mixed(scope,load_mixed(&tx,scope)?)
            .map_err(|e|Error::Integrity(format!("mixed replay: {e}")))?;
        if !state.is_complete()||state.frontier().get(&origin).copied().unwrap_or(0)!=last{
            return Err(Error::Invalid("catalog authoring requires a complete accepted journal".into()));
        }
        // Mixed replay already validated all catalog facts with the same
        // reducer and tighter shared budgets. Reuse its complete view for
        // the identical local intent checks; retain prospective full replay.
        let id=OpId{origin,seq:next_sequence(last)?};
        let event=prepare_event_from_complete_view(state.catalog().expect("complete"),command)
            .map_err(|e|Error::Invalid(format!("catalog intent: {e}")))?;
        let fact=CatalogFact{scope,id,event};
        let ops=state.into_complete_operations()
            .ok_or_else(||Error::Integrity("complete journal inventory unavailable".into()))?;
        let op=CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,fact,delivery:BTreeMap::new()};
        let mixed=MixedOperation::Catalog(op.clone());
        let record=encode_mixed(&mixed).map_err(|e|Error::Invalid(format!("catalog record: {e}")))?;
        check_room(total,bytes,record.len())?;
        let prospective=replay_mixed(scope,ops.into_values().chain([mixed]))
            .map_err(|e|Error::Invalid(format!("catalog prospective replay: {e}")))?;
        if !prospective.is_complete()||!prospective.accepted().contains_key(&id){
            return Err(Error::Invalid("catalog operation not accepted".into()));
        }
        drop(prospective);
        insert_local(&tx,scope,id,request,&record)?;
        let checksum=binding(scope,request,&fingerprint,&record);
        tx.execute("INSERT INTO catalog_local_request VALUES (?1,?2,?3,?4,?5)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
                request.as_bytes().as_slice(),fingerprint.as_slice(),checksum.as_slice()])?;
        // Read back the committed-to-be evidence, including trigger side effects.
        let stored=retry(&tx,scope,origin,request,&fingerprint)?
            .ok_or_else(||Error::Integrity("catalog receipt disappeared".into()))?;
        if stored!=op{return Err(Error::Integrity("catalog receipt operation changed".into()));}
        observe(&op,true)?;
        tx.commit()?;Ok(op)
    }

    pub(in crate::storage::sqlite) fn verify_catalog_requests(&self)->Result<()>{
        verify_request_bindings(&self.conn,None)
    }
}

/// Check every bound receipt in the selected author prefix, or all scopes
/// for snapshot verification. Receipts are not proof of semantic acceptance.
pub(super) fn verify_request_bindings(conn:&Connection,filter:Option<(Scope,Uuid)>)->Result<()>{
        // Use an indexable exact-scope query for local allocation. Keep
        // the independent all-scope scan for snapshot verification.
        const SELECT:&str="SELECT r.library,r.epoch,r.request,o.origin,o.seq,o.record,o.digest,
            c.command_digest,c.binding_digest FROM history_local_request r
            JOIN history_operation o USING(library,epoch,origin,seq)
            LEFT JOIN catalog_local_request c USING(library,epoch,request)
            WHERE (substr(o.record,1,4)=X'484C4331' OR c.request IS NOT NULL)";
        let sql=if filter.is_some(){format!("{SELECT} AND r.library=?2 AND r.epoch=?3 AND r.origin=?4 LIMIT ?1")}
            else{format!("{SELECT} LIMIT ?1")};
        let mut stmt=conn.prepare_cached(&sql)?;
        let limit=(MAX_JOURNAL_RECORDS+1) as i64;
        let mut rows=match &filter{
            Some((scope,origin))=>stmt.query(params![limit,scope.library.as_bytes().as_slice(),
                scope.epoch.as_bytes().as_slice(),origin.as_bytes().as_slice()])?,
            None=>stmt.query([limit])?,
        };
        let mut seen=0;
        while let Some(row)=rows.next()?{
            seen+=1;if seen>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("catalog receipt capacity exceeded".into()));}
            let library:Vec<u8>=row.get(0)?;let epoch:Vec<u8>=row.get(1)?;let request:Vec<u8>=row.get(2)?;
            let scope=Scope{library:parse_uuid(&library)?,epoch:parse_uuid(&epoch)?};
            let request=parse_uuid(&request)?;
            let origin:Vec<u8>=row.get(3)?;let seq:i64=row.get(4)?;
            let record:Vec<u8>=row.get(5)?;let digest:Vec<u8>=row.get(6)?;
            if !matches!(decoded_mixed(scope,&origin,seq,&record,&digest)?,MixedOperation::Catalog(_)){
                return Err(Error::Integrity("catalog intent attached to history receipt".into()));
            }
            let command:Option<Vec<u8>>=row.get(7)?;let checksum:Option<Vec<u8>>=row.get(8)?;
            let (Some(command),Some(checksum))=(command,checksum) else{
                return Err(Error::Integrity("catalog receipt missing intent binding".into()));
            };
            verify_binding(scope,request,&command,&checksum,&record)?;
        }
        if filter.is_none(){
            let total:i64=conn.query_row("SELECT count(*) FROM catalog_local_request",[],|r|r.get(0))?;
            if seen as i64!=total{return Err(Error::Integrity("catalog receipt inventory mismatch".into()));}
        }
        Ok(())
}
