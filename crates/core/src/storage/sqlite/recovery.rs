use super::Db;
use crate::{Error, RecoveryPage, Result};

impl Db {
    pub(crate) fn startup_recovery_page(&self,limit:usize) -> Result<RecoveryPage> {
        let last: Option<String> = self.conn.query_row(
            "SELECT last_import_id FROM recovery_cursor WHERE singleton=1",
            [],|r|r.get(0))?;
        let after = match last {
            Some(id) => self.conn.query_row("SELECT rowid FROM import_job WHERE id=?1",[id],|r|r.get(0))?,
            None => 0,
        };
        let page=self.recovery_page(after,limit)?;
        // Wrap only when the tail is exhausted. Never retry a failing job
        // twice in the same startup pass. New inserts are still discoverable.
        if page.job_ids.is_empty() && after!=0 {
            self.recovery_page(0,limit)
        } else {
            Ok(page)
        }
    }

    pub(crate) fn advance_recovery_cursor(&self,id:&str) -> Result<()> {
        // Commit before attempting file work. A crash during that attempt
        // does not prevent subsequent launches from visiting later jobs.
        // The job itself remains pending and can be retried after wrap.
        let changed=self.conn.execute(
            "UPDATE recovery_cursor SET last_import_id=?1 WHERE singleton=1",[id])?;
        if changed!=1 { return Err(Error::Integrity("missing recovery cursor".into())); }
        Ok(())
    }
}
