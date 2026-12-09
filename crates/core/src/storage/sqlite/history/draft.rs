use super::{decoded,parse_uuid,local::identity_uuid,replay::{JournalState,load_state}};
use crate::{Book,Checkpoint,Error,Result,history::*};
use crate::storage::sqlite::{Db,progress::write_checkpoint};
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use uuid::Uuid;

pub(super) fn read_draft(conn:&Connection,scope:Scope,edition:Uuid)->Result<Option<ProgressDraft>>{
    let data=conn.query_row("SELECT run_origin,run_seq,session,byte_offset,revision FROM history_draft
        WHERE library=?1 AND epoch=?2 AND edition_id=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),edition.to_string()],
        |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?;
    data.map(|(origin,seq,session,byte_offset,revision)|{
        if seq<=0||byte_offset<0||revision<=0{return Err(Error::Integrity("invalid draft coordinates".into()));}
        Ok(ProgressDraft{scope,edition,run_start:OpId{origin:parse_uuid(&origin)?,seq:seq as u64},
            session:parse_uuid(&session)?,checkpoint:Checkpoint{byte_offset,revision}})
    }).transpose()
}

pub(super) fn validate_run(state:&JournalState,draft:&ProgressDraft,book:&Book,profile:Option<Uuid>)->Result<()>{
    let Some(op)=state.accepted_history(&draft.run_start) else{
        return Err(Error::Invalid("draft requires an accepted run".into()));
    };
    validate_run_fact(op,draft,book,profile)
}

fn validate_run_fact(op:&Operation,draft:&ProgressDraft,book:&Book,profile:Option<Uuid>)->Result<()>{
    if op.scope!=draft.scope||op.id!=draft.run_start{return Err(Error::Integrity("cached run identity mismatch".into()));}
    let Event::RunStarted{profile:p,space,..}=&op.event else{
        return Err(Error::Invalid("draft run reference is not a creation fact".into()));
    };
    let hash=space.resource_hash.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
    if profile.is_some_and(|expected|expected!=*p)||space.edition!=draft.edition||
        space.byte_len!=book.bytes as u64||hash!=book.hash||
        draft.checkpoint.byte_offset<0||draft.checkpoint.byte_offset as u64>space.byte_len{
        return Err(Error::Invalid("draft does not match local edition/run/profile".into()));
    }
    Ok(())
}

/// Snapshot integrity is not semantic admission. For a collision-blocked
/// run, verify the original immutable RunStarted and exact local coordinates
/// as quarantined evidence, not an accepted run. All other invalid/pending
/// references still fail closed. No mutation path uses this exception.
pub(super) fn validate_snapshot_run(conn:&Connection,state:&JournalState,draft:&ProgressDraft,
    book:&Book,profile:Option<Uuid>)->Result<bool>{
    if state.accepted_history(&draft.run_start).is_some(){
        validate_run(state,draft,book,profile)?;
        return Ok(false);
    }
    if !state.collision_blocked(&draft.run_start){
        return Err(Error::Integrity("snapshot draft or producer requires an accepted or collision-blocked run".into()));
    }
    let id=draft.run_start;
    let (record,digest):(Vec<u8>,Vec<u8>)=conn.query_row(
        "SELECT record,digest FROM history_operation WHERE library=?1 AND epoch=?2 AND origin=?3 AND seq=?4",
        params![draft.scope.library.as_bytes().as_slice(),draft.scope.epoch.as_bytes().as_slice(),
            id.origin.as_bytes().as_slice(),id.seq as i64],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let op=decoded(draft.scope,id.origin.as_bytes(),id.seq as i64,&record,&digest)?;
    validate_run_fact(&op,draft,book,profile)?;
    Ok(true)
}

pub(super) fn has_run_draft(conn:&Connection,scope:Scope,run:OpId)->Result<bool>{
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM history_draft
        WHERE library=?1 AND epoch=?2 AND run_origin=?3 AND run_seq=?4)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
            run.origin.as_bytes().as_slice(),run.seq as i64],|r|r.get(0))?)
}

impl Db {
    pub(crate) fn history_draft(&self,scope:Scope,edition:Uuid)->Result<Option<ProgressDraft>>{
        if !self.checked_scopes()?.iter().any(|s|s.scope==scope){
            return Err(Error::Invalid("unknown journal scope".into()));
        }
        read_draft(&self.conn,scope,edition)
    }

    pub(crate) fn save_history_checkpoint(&mut self,write:&DraftWrite,book:&Book,lease:Option<&ProducerLease>)->Result<ProgressDraft>{
        if write.session.is_nil()||write.edition.is_nil()||write.run_start.origin.is_nil()||
            !(1..=MAX_INTEGER).contains(&write.run_start.seq)||write.expected_revision<0||
            write.byte_offset<0||book.edition_id!=write.edition.to_string(){
            return Err(Error::Invalid("invalid draft command".into()));
        }
        if !self.checked_scopes()?.iter().any(|s|s.scope==write.scope&&s.active){
            return Err(Error::Invalid("journal scope is absent or archived".into()));
        }
        let profile=identity_uuid(&self.identity()?.profile_id)?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let scope=write.scope;
        super::producer::guard(&tx,scope,write.edition,write.run_start,write.session,lease)?;
        let old=read_draft(&tx,scope,write.edition)?;
        if let Some(old)=&old {
            if old.run_start!=write.run_start||old.session!=write.session{
                return Err(Error::Invalid("unpublished draft belongs to another run or session".into()));
            }
            if old.checkpoint.revision!=write.expected_revision{
                return Err(Error::Conflict{expected:write.expected_revision,actual:old.checkpoint.revision});
            }
            // A backwards move is a distinct intent; never erase the
            // prior unpublished position by silently coalescing a rewind.
            if write.byte_offset<old.checkpoint.byte_offset{
                return Err(Error::Invalid("freeze previous draft before rewinding".into()));
            }
        } else {
            let count:i64=tx.query_row("SELECT count(*) FROM history_draft",[],|r|r.get(0))?;
            if count>=MAX_HISTORY_DRAFTS as i64{return Err(Error::Invalid("history draft capacity reached".into()));}
        }
        let revision=write.expected_revision.checked_add(1)
            .ok_or_else(||Error::Integrity("checkpoint revision exhausted".into()))?;
        let draft=ProgressDraft{scope,edition:write.edition,run_start:write.run_start,session:write.session,
            checkpoint:Checkpoint{byte_offset:write.byte_offset,revision}};
        // Own journal mutation paths clear the cache before writes. SQLite
        // data_version detects commits from other connections, even when
        // row counts are unchanged. Read it under the immediate transaction.
        let version:i64=tx.pragma_query_value(None,"data_version",|r|r.get(0))?;
        let hit=self.draft_run_cache.as_ref().filter(|c|c.scope==scope&&c.fact.id==draft.run_start&&c.data_version==version);
        if let Some(c)=hit {
            validate_run_fact(&c.fact,&draft,book,Some(profile))?;
        }else{
            self.draft_run_cache=None;
            let state=load_state(&tx,scope)?;
            validate_run(&state,&draft,book,Some(profile))?;
            let fact=state.accepted_history(&draft.run_start).expect("validated run").clone();
            self.draft_run_cache=Some(super::DraftRunCache{scope,data_version:version,fact});
        }
        let saved=write_checkpoint(&tx,&book.edition_id,write.byte_offset,write.expected_revision)?;
        debug_assert_eq!(saved,draft.checkpoint);
        tx.execute("INSERT INTO history_draft(library,epoch,edition_id,run_origin,run_seq,session,byte_offset,revision)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT(library,epoch,edition_id) DO UPDATE SET byte_offset=excluded.byte_offset,revision=excluded.revision",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),&book.edition_id,
                write.run_start.origin.as_bytes().as_slice(),write.run_start.seq as i64,
                write.session.as_bytes().as_slice(),write.byte_offset,revision])?;
        tx.commit()?;
        Ok(draft)
    }

    pub(in crate::storage::sqlite) fn verify_drafts(&self)->Result<usize>{
        let total:i64=self.conn.query_row("SELECT count(*) FROM history_draft",[],|r|r.get(0))?;
        if total>MAX_HISTORY_DRAFTS as i64{return Err(Error::Integrity("draft capacity exceeded".into()));}
        let profile=identity_uuid(&self.identity()?.profile_id)?;
        let mut seen=0;
        let mut quarantined=0;
        for entry in self.checked_scopes()?{
            let scope=entry.scope;
            let mut stmt=self.conn.prepare("SELECT edition_id FROM history_draft WHERE library=?1 AND epoch=?2 ORDER BY edition_id")?;
            let ids=stmt.query_map(params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()],
                |r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.is_empty(){continue;}
            let state=load_state(&self.conn,scope)?;
            for id in ids {
                let edition=identity_uuid(&id)?;
                let draft=read_draft(&self.conn,scope,edition)?
                    .ok_or_else(||Error::Integrity("draft missing".into()))?;
                let book=self.get(&id)?;
                if validate_snapshot_run(&self.conn,&state,&draft,&book,entry.active.then_some(profile))?{quarantined+=1;}
                if entry.active&&self.checkpoint(&id)?!=draft.checkpoint{
                    return Err(Error::Integrity("active draft/checkpoint mismatch".into()));
                }
                seen+=1;
            }
        }
        if seen!=total{return Err(Error::Integrity("draft inventory mismatch".into()));}
        Ok(quarantined)
    }
}
