use super::{Db, catalog::{SELECT, book}};
use crate::{Book, Error, Result, ImportStatus, RecoveryPage};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::application::ports::{ImportIntent, ImportRepository};

impl Db {
    pub(crate) fn begin_import(&self, intent: &ImportIntent) -> Result<()> {
        self.conn.execute(
            "INSERT INTO import_job(id,hash,bytes,state,title,stage_id) VALUES (?1,?2,?3,'pending',?4,?5)",
            params![intent.id, intent.hash, intent.bytes, intent.title, intent.stage_id],
        )?;
        Ok(())
    }

    pub(crate) fn recovery_page(&self, after: i64, limit: usize) -> Result<RecoveryPage> {
        if after < 0 || !(1..=64).contains(&limit) {
            return Err(Error::Invalid("recovery requires nonnegative cursor and limit 1..=64".into()));
        }
        // Keyset traversal: failures before the cursor cannot starve later jobs.
        // No deletion or rowid reuse is supported in E0.
        let mut stmt = self.conn.prepare(
            "SELECT rowid,id FROM import_job WHERE rowid>?1 AND (state='pending' OR (state='interrupted' AND title IS NOT NULL AND stage_id IS NOT NULL)) ORDER BY rowid LIMIT ?2",
        )?;
        let mut rows = stmt.query_map(params![after, (limit + 1) as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > limit;
        if more { rows.pop(); }
        let next_after = if more { rows.last().map(|(rowid, _)| *rowid) } else { None };
        Ok(RecoveryPage { job_ids: rows.into_iter().map(|(_, id)| id).collect(), next_after })
    }

    pub(crate) fn unfinished_import(&self, id: &str) -> Result<ImportIntent> {
        self.conn.query_row(
            "SELECT id,hash,bytes,title,stage_id FROM import_job WHERE id=?1 AND state IN ('pending','interrupted')",
            [id],
            |r| Ok(ImportIntent { id:r.get(0)?, hash:r.get(1)?, bytes:r.get(2)?, title:r.get(3)?, stage_id:r.get(4)? }),
        ).optional()?.ok_or_else(|| Error::NotFound(format!("unfinished import {id}")))
    }

    pub(crate) fn interrupt_import(&self, id: &str, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE import_job SET state='interrupted',last_error=?2 WHERE id=?1 AND state!='completed'",
            params![id, reason],
        )?;
        Ok(())
    }

    pub(crate) fn finish_import(&mut self, intent: &ImportIntent) -> Result<Book> {
        let title = intent.title.as_deref().ok_or_else(|| Error::Integrity("import has no title".into()))?;
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE import_job SET state='completed',last_error=NULL WHERE id=?1 AND hash=?2 AND bytes=?3 AND title=?4 AND stage_id=?5 AND state IN ('pending','interrupted')",
            params![intent.id, intent.hash, intent.bytes, title, intent.stage_id],
        )?;
        if changed != 1 {
            return Err(Error::Integrity("import job mismatch".into()));
        }
        let existing = tx.query_row(&format!("{SELECT} WHERE e.asset_hash=?1"), [&intent.hash], book).optional()?;
        let result = if let Some(existing) = existing {
            if existing.bytes != intent.bytes {
                return Err(Error::Integrity("asset length mismatch".into()));
            }
            existing
        } else {
            let work = Uuid::new_v4().to_string();
            let edition = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO asset VALUES (?1,?2)", params![intent.hash, intent.bytes])?;
            tx.execute("INSERT INTO work VALUES (?1,?2)", params![work, title])?;
            tx.execute("INSERT INTO edition VALUES (?1,?2,?3,'txt')", params![edition, work, intent.hash])?;
            Book { edition_id: edition, title: title.into(), hash: intent.hash.clone(), bytes: intent.bytes }
        };
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn import_status(&self) -> Result<Vec<ImportStatus>> {
        let mut stmt = self.conn.prepare("SELECT id,title,state,last_error FROM import_job ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| Ok(ImportStatus {
            id:r.get(0)?, title:r.get(1)?, state:r.get(2)?, error:r.get(3)?,
        }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod resource_tests;

impl ImportRepository for Db {
    fn record(&self,intent:&ImportIntent)->Result<()>{self.begin_import(intent)}
    fn finish(&mut self,intent:&ImportIntent)->Result<Book>{self.finish_import(intent)}
    fn interrupt(&self,id:&str,reason:&str)->Result<()>{self.interrupt_import(id,reason)}
    fn unfinished(&self,id:&str)->Result<ImportIntent>{self.unfinished_import(id)}
}
