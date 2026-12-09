use super::{decoded,parse_uuid,draft::{read_draft,validate_run},local::{identity_uuid,load_ops,prepare_append}};
use crate::{Error,Result,history::*};
use crate::storage::sqlite::Db;
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use uuid::Uuid;

struct Receipt {
    edition:Uuid,
    revision:i64,
    operation:Operation,
}

fn receipt(conn:&Connection,scope:Scope,request:Uuid)->Result<Option<Receipt>>{
    let row=conn.query_row("SELECT f.edition_id,f.revision,o.origin,o.seq,o.record,o.digest
        FROM history_freeze f JOIN history_local_request r USING(library,epoch,request)
        JOIN history_operation o USING(library,epoch,origin,seq)
        WHERE f.library=?1 AND f.epoch=?2 AND f.request=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),request.as_bytes().as_slice()],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,
            r.get::<_,i64>(3)?,r.get::<_,Vec<u8>>(4)?,r.get::<_,Vec<u8>>(5)?))).optional()?;
    row.map(|(edition,revision,origin,seq,record,digest)|{
        if revision<=0{return Err(Error::Integrity("invalid freeze revision".into()));}
        Ok(Receipt{edition:identity_uuid(&edition)?,revision,operation:decoded(scope,&origin,seq,&record,&digest)?})
    }).transpose()
}

fn validate_predecessor(state:&Replay,draft:&ProgressDraft,origin:Uuid,expected:Option<OpId>)->Result<()>{
    let view=project_history_from_replay(state,draft.run_start)
        .map_err(|e|Error::Integrity(format!("freeze history: {e}")))?;
    let heads:Vec<_>=view.candidates.iter().filter(|c|
        c.id.origin==origin&&c.session==draft.session&&c.kind==PositionKind::Active).map(|c|c.id).collect();
    // Only the local session's unique active head can be replaced.
    // Other devices, even those with the same session UUID, are not adopted.
    match heads.as_slice(){
        [] if expected.is_none()=>Ok(()),
        [id] if expected==Some(*id)=>Ok(()),
        _=>Err(Error::Invalid("freeze predecessor changed or local session has competing heads".into())),
    }
}

impl Db {
    pub(crate) fn freeze_history_draft(&mut self,freeze:&FreezeDraft,lease:Option<&ProducerLease>)->Result<Operation>{
        let event=freeze.event()?;
        let d=&freeze.expected;
        let scope=d.scope;
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        let identity=self.identity()?;
        let origin=identity_uuid(&identity.origin_id)?;
        let profile=identity_uuid(&identity.profile_id)?;
        let book=self.get(&d.edition.to_string())?;
        let current=self.checkpoint(&book.edition_id)?;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        super::producer::guard(&tx,scope,d.edition,d.run_start,d.session,lease)?;
        // A retry never consumes a newer draft, and need not validate the
        // current predecessor or revision after the original commit.
        if let Some(old)=receipt(&tx,scope,freeze.request)?{
            if old.edition!=d.edition||old.revision!=d.checkpoint.revision||
                old.operation.id.origin!=origin||old.operation.event!=event {
                return Err(Error::Invalid("freeze request ID reused for different draft".into()));
            }
            return Ok(old.operation);
        }
        let used:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM history_local_request
            WHERE library=?1 AND epoch=?2 AND request=?3)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),freeze.request.as_bytes().as_slice()],
            |r|r.get(0))?;
        if used{return Err(Error::Invalid("request already belongs to another local command".into()));}
        if read_draft(&tx,scope,d.edition)?.as_ref()!=Some(d)||current!=d.checkpoint{
            return Err(Error::Invalid("draft changed; refresh before freezing".into()));
        }
        let ops=load_ops(&tx,scope)?;
        let state=replay(scope,ops).map_err(|e|Error::Integrity(format!("freeze replay: {e}")))?;
        validate_run(&state,d,&book,Some(profile))?;
        validate_predecessor(&state,d,origin,freeze.supersedes)?;
        // Do not retain or reuse this pre-delete replay for prepare_append:
        // that path independently validates the journal after draft deletion.
        drop(state);
        // Delete only the exact validated draft inside this transaction.
        // prepare_append's ordinary pending-draft guard stays in force
        // for every other caller. Rollback restores the draft on any error.
        let changed=tx.execute("DELETE FROM history_draft WHERE library=?1 AND epoch=?2 AND edition_id=?3 AND revision=?4",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),&book.edition_id,d.checkpoint.revision])?;
        if changed!=1{return Err(Error::Integrity("freeze lost draft".into()));}
        let op=prepare_append(&tx,scope,origin,profile,freeze.request,&LocalHistoryCommand::Record(event),true)?;
        tx.execute("INSERT INTO history_freeze(library,epoch,request,edition_id,revision) VALUES (?1,?2,?3,?4,?5)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),freeze.request.as_bytes().as_slice(),
                &book.edition_id,d.checkpoint.revision])?;
        tx.commit()?;
        Ok(op)
    }

    pub(in crate::storage::sqlite) fn verify_freezes(&self)->Result<()>{
        let mut stmt=self.conn.prepare("SELECT library,epoch,request FROM history_freeze LIMIT ?1")?;
        let mut rows=stmt.query([(MAX_JOURNAL_RECORDS+1) as i64])?;
        let mut seen=0;
        while let Some(row)=rows.next()?{
            seen+=1;
            if seen>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("freeze receipt capacity exceeded".into()));}
            let library:Vec<u8>=row.get(0)?;let epoch:Vec<u8>=row.get(1)?;let request:Vec<u8>=row.get(2)?;
            let scope=Scope{library:parse_uuid(&library)?,epoch:parse_uuid(&epoch)?};
            let old=receipt(&self.conn,scope,parse_uuid(&request)?)?
                .ok_or_else(||Error::Integrity("freeze receipt missing operation".into()))?;
            let Event::PositionRecorded{run_start,byte_offset,kind:PositionKind::Active,..}=old.operation.event else{
                return Err(Error::Integrity("freeze receipt is not an active position".into()));
            };
            let (record,digest):(Vec<u8>,Vec<u8>)=self.conn.query_row(
                "SELECT record,digest FROM history_operation WHERE library=?1 AND epoch=?2 AND origin=?3 AND seq=?4",
                params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
                    run_start.origin.as_bytes().as_slice(),run_start.seq as i64],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let run=decoded(scope,run_start.origin.as_bytes(),run_start.seq as i64,&record,&digest)?;
            let Event::RunStarted{space,..}=run.event else{
                return Err(Error::Integrity("freeze receipt references wrong fact".into()));
            };
            if space.edition!=old.edition||byte_offset>space.byte_len{
                return Err(Error::Integrity("freeze receipt coordinate mismatch".into()));
            }
        }
        Ok(())
    }
}
