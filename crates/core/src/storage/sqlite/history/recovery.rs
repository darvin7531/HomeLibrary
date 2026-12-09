use super::{read_records,usage,check_room,local::{identity_uuid,insert_local},catalog_local::{binding,retry}};
use crate::{Error,Result,history::Scope,mixed_journal::{CatalogEnvelope,RecoveryPlan,RecoveryPreview,
    preview_records,prepare_recovery,recovery_plan_digest}};
use crate::storage::sqlite::Db;
use rusqlite::{TransactionBehavior,params};

impl Db{
    pub(crate) fn recovery_preview(&self,source:Scope)->Result<RecoveryPreview>{
        if !self.checked_scopes()?.iter().any(|s|s.scope==source&&!s.active){
            return Err(Error::Invalid("recovery source must be archived".into()));
        }
        usage(&self.conn)?;
        let records=read_records(&self.conn,source,|record,_|Ok(record))?;
        preview_records(source,&records).map_err(|e|Error::Invalid(e.into()))
    }

    pub(crate) fn recover_catalog(&mut self,plan:&RecoveryPlan)->Result<Vec<CatalogEnvelope>>{
        recovery_plan_digest(plan).map_err(|e|Error::Invalid(e.into()))?;
        let scopes=self.checked_scopes()?;
        if !scopes.iter().any(|s|s.scope==plan.source&&!s.active)||
            !scopes.iter().any(|s|s.scope==plan.target&&s.active){
            return Err(Error::Invalid("recovery requires archived source and active independent target".into()));
        }
        let origin=identity_uuid(&self.identity()?.origin_id)?;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut total,mut used)=usage(&tx)?;
        let records=read_records(&tx,plan.source,|record,_|Ok(record))?;
        let preview=preview_records(plan.source,&records).map_err(|e|Error::Invalid(e.into()))?;
        drop(records);
        let prepared=prepare_recovery(&preview,plan,origin).map_err(|e|Error::Invalid(e.into()))?;
        drop(preview);
        let mut prior=Vec::new();
        for (s,(op,_,fingerprint)) in plan.selections.iter().zip(&prepared){
            if let Some(old)=retry(&tx,plan.target,origin,s.request,fingerprint)?{
                if old!=*op{return Err(Error::Integrity("recovery receipt differs from reviewed plan".into()));}
                prior.push(old);
            }
        }
        if prior.len()==prepared.len(){return Ok(prior);}
        if !prior.is_empty(){return Err(Error::Integrity("partial recovery receipt set".into()));}
        let existing:i64=tx.query_row("SELECT count(*) FROM history_operation WHERE library=?1 AND epoch=?2",
            params![plan.target.library.as_bytes().as_slice(),plan.target.epoch.as_bytes().as_slice()],|r|r.get(0))?;
        if existing!=0{return Err(Error::Invalid("new recovery requires an empty target journal".into()));}
        for (s,(op,record,fingerprint)) in plan.selections.iter().zip(&prepared){
            check_room(total,used,record.len())?;
            insert_local(&tx,plan.target,op.fact.id,s.request,record)?;
            let checksum=binding(plan.target,s.request,fingerprint,record);
            tx.execute("INSERT INTO catalog_local_request VALUES (?1,?2,?3,?4,?5)",
                params![plan.target.library.as_bytes().as_slice(),plan.target.epoch.as_bytes().as_slice(),
                    s.request.as_bytes().as_slice(),fingerprint.as_slice(),checksum.as_slice()])?;
            total+=1;used+=record.len();
        }
        // Verify all new receipts after all writes; fail atomic on mismatch.
        let mut result=Vec::new();
        for (s,(op,_,fingerprint)) in plan.selections.iter().zip(&prepared){
            let stored=retry(&tx,plan.target,origin,s.request,fingerprint)?
                .ok_or_else(||Error::Integrity("recovery receipt missing".into()))?;
            if stored!=*op{return Err(Error::Integrity("recovery receipt changed".into()));}
            result.push(stored);
        }
        let stored=read_records(&tx,plan.target,|record,_|Ok(record))?;
        if !stored.iter().eq(prepared.iter().map(|(_,record,_)|record)){
            return Err(Error::Integrity("recovery target inventory changed".into()));
        }
        tx.commit()?;Ok(result)
    }
}
