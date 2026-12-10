use super::{usage,check_room,decoded_mixed,load_mixed,parse_uuid,replay::{JournalState,replay_stored}};
use crate::mixed_journal::MixedOperation;
use crate::{Error,Result,history::*};
use crate::storage::sqlite::Db;
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) fn identity_uuid(value:&str)->Result<Uuid>{
    let id=Uuid::parse_str(value).map_err(|_|Error::Integrity("history requires UUID identity".into()))?;
    if id.is_nil(){return Err(Error::Integrity("nil history identity".into()));}
    Ok(id)
}

fn validate_profile(event:&Event,state:&JournalState,profile:Uuid)->Result<()>{
    let owner=match event {
        Event::SharedResumeChosen{..}=>return Err(Error::Invalid("shared choice requires guarded authoring".into())),
        Event::RunStarted{profile,..}=>Some(*profile),
        Event::PositionRecorded{run_start,..}|Event::TraversalRecorded{run_start,..}|
        Event::ResumeChosen{run_start,..}=>state.accepted_history(run_start).and_then(|op|{
            if let Event::RunStarted{profile,..}=&op.event{Some(*profile)}else{None}
        }),
    };
    if owner!=Some(profile){return Err(Error::Invalid("local history requires an accepted run for the local profile".into()));}
    Ok(())
}

// The operation table is the sequence source; receipts prove that local
// origin records were created through this authoring path. No second counter.
pub(super) fn prepare_append(conn:&Connection,scope:Scope,origin:Uuid,profile:Uuid,request:Uuid,
    command:&LocalHistoryCommand,from_freeze:bool)->Result<Operation>{
    let intended=command.intended(scope)?;
    let lib=scope.library.as_bytes().as_slice();let epoch=scope.epoch.as_bytes().as_slice();
    let req=request.as_bytes().as_slice();
    // A retry is checked before current context validation. An already
    // committed command must return its original result even after new events.
    let old=conn.query_row(
        "SELECT o.origin,o.seq,o.record,o.digest FROM history_local_request r
         JOIN history_operation o USING(library,epoch,origin,seq)
         WHERE r.library=?1 AND r.epoch=?2 AND r.request=?3",
        params![lib,epoch,req],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,
            r.get::<_,Vec<u8>>(2)?,r.get::<_,Vec<u8>>(3)?))).optional()?;
    if let Some((old_origin,seq,record,digest))=old{
        let MixedOperation::History(op)=decoded_mixed(scope,&old_origin,seq,&record,&digest)? else{
            return Err(Error::Invalid("local request ID belongs to a catalog command".into()));
        };
        if op.id.origin!=origin||op.event!=intended{
            return Err(Error::Invalid("local request ID already used for a different command".into()));
        }
        return Ok(op);
    }
    // Do not publish positions or choices past an unpublished draft.
    // A successful earlier request retry was handled above.
    let target=match &intended {
        Event::SharedResumeChosen{..}=>return Err(Error::Invalid("shared choice requires guarded authoring".into())),
        Event::RunStarted{..}=>None,
        Event::PositionRecorded{run_start,..}|Event::TraversalRecorded{run_start,..}|
        Event::ResumeChosen{run_start,..}=>Some(*run_start),
    };
    if let Some(run)=target && super::draft::has_run_draft(conn,scope,run)? {
        return Err(Error::Invalid("run has an unpublished draft; freeze required".into()));
    }
    let (total,bytes)=usage(conn)?;
    check_room(total,bytes,0)?;
    let last=local_prefix(conn,scope,origin)?;
    let state=replay_stored(scope,load_mixed(conn,scope)?)?;
    if state.frontier(origin)!=last{
        return Err(Error::Integrity("local history prefix is not accepted".into()));
    }
    validate_profile(&intended,&state,profile)?;
    if let Event::RunStarted{space,..}=&intended{
        super::txt_bridge::guard_linked_start(conn,scope,space,&state)?;
    }
    // Position/traversal callbacks for a managed edition must use its
    // fenced path. The private freeze transaction is the sole exception.
    if !from_freeze {
        let run=match &intended{
            Event::PositionRecorded{run_start,..}|Event::TraversalRecorded{run_start,..}=>Some(*run_start),
            _=>None,
        };
        if let Some(run)=run
            && let Some(Operation{event:Event::RunStarted{space,..},..})=state.accepted_history(&run)
            && super::producer::read_lease(conn,scope,space.edition)?.is_some(){
            return Err(Error::Invalid("managed edition requires fenced progress".into()));
        }
    }
    let event=match command{
        LocalHistoryCommand::Record(_)=>intended,
        LocalHistoryCommand::Choose{expected,selected}=>state.prepare_choice(scope,expected,*selected)
            .map_err(|e|Error::Invalid(format!("resume choice: {e}")))?,
    };
    let seq=next_sequence(last)?;
    let op=Operation{scope,id:OpId{origin,seq},schema:OP_SCHEMA,delivery:BTreeMap::new(),event};
    let encoded=encode_operation(&op).map_err(|e|Error::Invalid(format!("local operation: {e}")))?;
    check_room(total,bytes,encoded.len())?;
    let ops=match state.into_complete_operations(){
        Some(ops)=>ops,
        // Pending/rejected facts are not all in the accepted map. Reload
        // the complete checked inventory within this same transaction.
        None=>load_mixed(conn,scope)?,
    };
    let next=replay_stored(scope,ops.into_iter().chain([MixedOperation::History(op.clone())]).collect())?;
    if next.accepted_history(&op.id).is_none(){
        return Err(Error::Invalid("local operation has invalid or unresolved historical references".into()));
    }
    insert_local(conn,scope,op.id,request,&encoded)?;
    Ok(op)
}

use sha2::{Digest,Sha256};

// Both domains allocate from the same immutable prefix, under the caller's
// immediate transaction. There is no separate sequence counter.
pub(super) fn local_prefix(conn:&Connection,scope:Scope,origin:Uuid)->Result<u64>{
    let lib=scope.library.as_bytes().as_slice();let epoch=scope.epoch.as_bytes().as_slice();
    let source=origin.as_bytes().as_slice();
    let (n,last):(i64,i64)=conn.query_row(
        "SELECT count(*),coalesce(max(seq),0) FROM history_operation
         WHERE library=?1 AND epoch=?2 AND origin=?3",params![lib,epoch,source],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let receipts:i64=conn.query_row(
        "SELECT count(*) FROM history_local_request WHERE library=?1 AND epoch=?2 AND origin=?3",
        params![lib,epoch,source],|r|r.get(0))?;
    if n!=last||n!=receipts||last<0{
        return Err(Error::Integrity("local journal has gaps or unreceipted operations".into()));
    }
    // An existing receipt is insufficient: verify its immutable binding
    // before allocating any new local operation, including history/freeze.
    super::catalog_local::verify_request_bindings(conn,Some((scope,origin)))?;
    Ok(last as u64)
}
pub(super) fn next_sequence(last:u64)->Result<u64>{
    last.checked_add(1).filter(|seq|*seq<=MAX_INTEGER)
        .ok_or_else(||Error::Integrity("local sequence overflow".into()))
}
pub(super) fn insert_local(conn:&Connection,scope:Scope,id:OpId,request:Uuid,encoded:&[u8])->Result<()>{
    insert_local_with(conn,scope,id,request,encoded,||Ok(()))
}

// Internal observation between canonical row and receipt; the caller owns
// the transaction. Normal paths use a no-op; no public fault-injection API.
pub(super) fn insert_local_with(conn:&Connection,scope:Scope,id:OpId,request:Uuid,encoded:&[u8],
    observe:impl FnOnce()->Result<()>)->Result<()>{
    let lib=scope.library.as_bytes().as_slice();let epoch=scope.epoch.as_bytes().as_slice();
    let origin=id.origin.as_bytes().as_slice();let req=request.as_bytes().as_slice();
    let digest:[u8;32]=Sha256::digest(encoded).into();
    conn.execute("INSERT INTO history_operation(library,epoch,origin,seq,record,digest) VALUES (?1,?2,?3,?4,?5,?6)",
        params![lib,epoch,origin,id.seq as i64,encoded,digest.as_slice()])?;
    observe()?;
    conn.execute("INSERT INTO history_local_request(library,epoch,request,origin,seq) VALUES (?1,?2,?3,?4,?5)",
        params![lib,epoch,req,origin,id.seq as i64])?;
    Ok(())
}

impl Db{
    pub(crate) fn history_append(&mut self,scope:Scope,request:Uuid,command:&LocalHistoryCommand)->Result<Operation>{
        self.history_append_observed(scope,request,command,|_,_|Ok(()))
    }

    pub(crate) fn history_append_observed(&mut self,scope:Scope,request:Uuid,command:&LocalHistoryCommand,
        observe:impl FnOnce(&Operation,bool)->Result<()>)->Result<Operation>{
        if request.is_nil(){return Err(Error::Invalid("nil local history request".into()));}
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        let identity=self.identity()?;
        let origin=identity_uuid(&identity.origin_id)?;
        let profile=identity_uuid(&identity.profile_id)?;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let is_freeze:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM history_freeze
            WHERE library=?1 AND epoch=?2 AND request=?3)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),request.as_bytes().as_slice()],|r|r.get(0))?;
        if is_freeze{return Err(Error::Invalid("request belongs to a draft freeze".into()));}
        let existed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM history_local_request
            WHERE library=?1 AND epoch=?2 AND request=?3)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),request.as_bytes().as_slice()],|r|r.get(0))?;
        let op=prepare_append(&tx,scope,origin,profile,request,command,false)?;
        observe(&op,!existed)?;
        tx.commit()?;
        Ok(op)
    }

    pub(in crate::storage::sqlite) fn verify_local_requests(&self)->Result<()>{
        // FK checking in snapshot inspection covers missing operation rows.
        // Validate receipt IDs and require active-scope receipts to use the
        // current local origin; archived origins must remain unchanged.
        let identity=self.identity()?;
        let mut stmt=self.conn.prepare("SELECT r.request,r.origin,s.active FROM history_local_request r
            JOIN history_scope s USING(library,epoch) LIMIT ?1")?;
        let mut rows=stmt.query([(MAX_JOURNAL_RECORDS+1) as i64])?;
        let mut seen=0;
        while let Some(row)=rows.next()?{
            seen+=1;
            if seen>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("too many journal receipts".into()));}
            let req:Vec<u8>=row.get(0)?;let origin:Vec<u8>=row.get(1)?;
            parse_uuid(&req)?;
            let origin=parse_uuid(&origin)?;
            if row.get::<_,i64>(2)?==1&&origin!=identity_uuid(&identity.origin_id)?{
                return Err(Error::Integrity("active journal receipt has wrong origin".into()));
            }
        }
        Ok(())
    }
}

impl Db{
    /// HLC1 never had a supported unreceipted local-authoring path.
    /// Legacy HLJ1 v6 evidence is deliberately preserved, even without
    /// receipts; it cannot be adopted by local_prefix. Archived origins
    /// with all receipts removed cannot be inferred from old schemas.
    pub(in crate::storage::sqlite) fn verify_catalog_author_inventory(&self)->Result<()>{
        let origin=identity_uuid(&self.identity()?.origin_id)?;
        let missing:bool=self.conn.query_row("SELECT EXISTS(
            SELECT 1 FROM history_operation o JOIN history_scope s USING(library,epoch)
            LEFT JOIN history_local_request r USING(library,epoch,origin,seq)
            WHERE substr(o.record,1,4)=X'484C4331' AND r.request IS NULL AND
                ((s.active=1 AND o.origin=?1) OR
                 (s.active=0 AND EXISTS(SELECT 1 FROM history_local_request known
                    WHERE known.library=o.library AND known.epoch=o.epoch AND known.origin=o.origin))))",
            [origin.as_bytes().as_slice()],|r|r.get(0))?;
        if missing{return Err(Error::Integrity("local catalog operation missing author receipt".into()));}
        Ok(())
    }
}
