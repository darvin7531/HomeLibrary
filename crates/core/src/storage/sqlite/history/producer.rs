use super::{parse_uuid,draft::{read_draft,validate_run},local::{identity_uuid,load_ops}};
use crate::{Checkpoint,Error,Result,history::*};
use crate::storage::sqlite::Db;
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use uuid::Uuid;

pub(super) fn read_lease(conn:&Connection,scope:Scope,edition:Uuid)->Result<Option<ProducerLease>>{
    let row=conn.query_row("SELECT run_origin,run_seq,session,generation FROM history_producer
        WHERE library=?1 AND epoch=?2 AND edition_id=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),edition.to_string()],
        |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,i64>(3)?))).optional()?;
    row.map(|(origin,seq,session,generation)|{
        if seq<=0||generation<=0{return Err(Error::Integrity("invalid producer generation or run".into()));}
        Ok(ProducerLease{scope,edition,run_start:OpId{origin:parse_uuid(&origin)?,seq:seq as u64},
            session:parse_uuid(&session)?,generation})
    }).transpose()
}

pub(super) fn guard(conn:&Connection,scope:Scope,edition:Uuid,run:OpId,session:Uuid,
    supplied:Option<&ProducerLease>)->Result<()>{
    let current=read_lease(conn,scope,edition)?;
    match (current.as_ref(),supplied){
        (None,None)=>Ok(()), // legacy unmanaged edition
        (Some(current),Some(lease)) if current==lease&&lease.run_start==run&&lease.session==session=>Ok(()),
        _=>Err(Error::Invalid("stale or missing producer generation".into())),
    }
}

impl Db {
    pub(crate) fn history_producer(&self,scope:Scope,edition:Uuid)->Result<Option<ProducerLease>>{
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        read_lease(&self.conn,scope,edition)
    }

    pub(crate) fn claim_history_producer(&mut self,claim:&ProducerClaim)->Result<ProducerLease>{
        let scope=claim.scope;
        if claim.edition.is_nil()||claim.session.is_nil()||claim.run_start.origin.is_nil()||
            !(1..=MAX_INTEGER).contains(&claim.run_start.seq)||claim.expected_generation<0{
            return Err(Error::Invalid("invalid producer claim".into()));
        }
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        let profile=identity_uuid(&self.identity()?.profile_id)?;
        let book=self.get(&claim.edition.to_string())?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old=read_lease(&tx,scope,claim.edition)?;
        let actual=old.as_ref().map_or(0,|p|p.generation);
        if actual!=claim.expected_generation{
            return Err(Error::Conflict{expected:claim.expected_generation,actual});
        }
        if let Some(d)=read_draft(&tx,scope,claim.edition)?
            && (d.run_start!=claim.run_start||d.session!=claim.session){
            return Err(Error::Invalid("freeze existing draft before changing producer session".into()));
        }
        if old.is_none(){
            let count:i64=tx.query_row("SELECT count(*) FROM history_producer",[],|r|r.get(0))?;
            if count>=MAX_HISTORY_PRODUCERS as i64{return Err(Error::Invalid("producer capacity reached".into()));}
        }
        let state=replay(scope,load_ops(&tx,scope)?)
            .map_err(|e|Error::Integrity(format!("producer replay: {e}")))?;
        validate_run(&state,&ProgressDraft{scope,edition:claim.edition,run_start:claim.run_start,
            session:claim.session,checkpoint:Checkpoint{byte_offset:0,revision:0}},&book,Some(profile))?;
        let generation=actual.checked_add(1).ok_or_else(||Error::Integrity("producer generation exhausted".into()))?;
        tx.execute("INSERT INTO history_producer(library,epoch,edition_id,run_origin,run_seq,session,generation)
            VALUES (?1,?2,?3,?4,?5,?6,?7)
            ON CONFLICT(library,epoch,edition_id) DO UPDATE SET run_origin=excluded.run_origin,
                run_seq=excluded.run_seq,session=excluded.session,generation=excluded.generation",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),&book.edition_id,
                claim.run_start.origin.as_bytes().as_slice(),claim.run_start.seq as i64,
                claim.session.as_bytes().as_slice(),generation])?;
        tx.commit()?;
        Ok(ProducerLease{scope,edition:claim.edition,run_start:claim.run_start,session:claim.session,generation})
    }

    pub(in crate::storage::sqlite) fn verify_producers(&self)->Result<()>{
        let total:i64=self.conn.query_row("SELECT count(*) FROM history_producer",[],|r|r.get(0))?;
        if total>MAX_HISTORY_PRODUCERS as i64{return Err(Error::Integrity("producer capacity exceeded".into()));}
        let profile=identity_uuid(&self.identity()?.profile_id)?;
        let mut seen=0;
        for entry in self.checked_scopes()?{
            let scope=entry.scope;
            let mut stmt=self.conn.prepare("SELECT edition_id FROM history_producer WHERE library=?1 AND epoch=?2 ORDER BY edition_id")?;
            let ids=stmt.query_map(params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()],
                |r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.is_empty(){continue;}
            let state=replay(scope,load_ops(&self.conn,scope)?)
                .map_err(|e|Error::Integrity(format!("producer replay: {e}")))?;
            for id in ids{
                let edition=identity_uuid(&id)?;
                let lease=read_lease(&self.conn,scope,edition)?.ok_or_else(||Error::Integrity("producer missing".into()))?;
                let book=self.get(&id)?;
                validate_run(&state,&ProgressDraft{scope,edition,run_start:lease.run_start,
                    session:lease.session,checkpoint:Checkpoint{byte_offset:0,revision:0}},&book,entry.active.then_some(profile))?;
                if let Some(d)=read_draft(&self.conn,scope,edition)?
                    && (d.run_start!=lease.run_start||d.session!=lease.session){
                    return Err(Error::Integrity("producer/draft mismatch".into()));
                }
                seen+=1;
            }
        }
        if seen!=total{return Err(Error::Integrity("producer inventory mismatch".into()));}
        Ok(())
    }
}
