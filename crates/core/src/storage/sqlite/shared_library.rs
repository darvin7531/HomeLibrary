use super::Db;
use crate::{Error, Result, history::Scope};
use rusqlite::{Connection, TransactionBehavior, params};
use uuid::Uuid;

fn empty(conn: &Connection) -> Result<bool> {
    let count: i64 = conn.query_row("SELECT
        (SELECT count(*) FROM asset)+(SELECT count(*) FROM work)+
        (SELECT count(*) FROM edition)+(SELECT count(*) FROM checkpoint)+
        (SELECT count(*) FROM import_job)+(SELECT count(*) FROM durable_job)+
        (SELECT count(*) FROM history_scope)", [], |r| r.get(0))?;
    Ok(count == 0)
}

impl Db {
    pub(crate) fn join_preflight(&self, scope: Scope, profile: Uuid, local: Uuid) -> Result<bool> {
        let identity = self.identity()?;
        if Uuid::parse_str(&identity.origin_id).ok() != Some(local) {
            return Err(Error::Invalid("join must retain the local origin".into()));
        }
        if Uuid::parse_str(&identity.library_id).ok() == Some(scope.library) &&
            Uuid::parse_str(&identity.profile_id).ok() == Some(profile) &&
            self.history_scopes()?.iter().any(|s| s.active && s.scope == scope) {
            return Ok(true);
        }
        if !empty(&self.conn)? {
            return Err(Error::Invalid("joining requires an empty library root; use a separate root".into()));
        }
        Ok(false)
    }

    pub(crate) fn join_empty_scope(&mut self, scope: Scope, profile: Uuid, local: Uuid) -> Result<()> {
        if self.join_preflight(scope, profile, local)? { return Ok(()); }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !empty(&tx)? { return Err(Error::Invalid("join root is no longer empty".into())); }
        let changed = tx.execute("UPDATE identity SET library_id=?1,profile_id=?2
            WHERE singleton=1 AND origin_id=?3",
            params![scope.library.to_string(),profile.to_string(),local.to_string()])?;
        if changed != 1 { return Err(Error::Integrity("join local identity changed".into())); }
        tx.execute("INSERT INTO history_scope(library,epoch,active) VALUES(?1,?2,1)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()])?;
        tx.commit()?;
        self.draft_run_cache = None;
        Ok(())
    }
}
