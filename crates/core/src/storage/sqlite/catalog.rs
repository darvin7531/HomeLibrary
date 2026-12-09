use super::Db;
use crate::{Book, Error, Result};
use rusqlite::{OptionalExtension, Row, params};
use uuid::Uuid;

const SELECT: &str = "SELECT e.id,w.title,a.hash,a.bytes FROM edition e JOIN work w ON w.id=e.work_id JOIN asset a ON a.hash=e.asset_hash";

fn book(row: &Row<'_>) -> rusqlite::Result<Book> {
    Ok(Book { edition_id: row.get(0)?, title: row.get(1)?, hash: row.get(2)?, bytes: row.get(3)? })
}

impl Db {
    pub(crate) fn list(&self) -> Result<Vec<Book>> {
        let mut stmt = self.conn.prepare(&format!("{SELECT} ORDER BY w.title,e.id"))?;
        let rows = stmt.query_map([], book)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn get(&self, id: &str) -> Result<Book> {
        self.conn.query_row(&format!("{SELECT} WHERE e.id=?1"), [id], book)
            .optional()?.ok_or_else(|| Error::NotFound(id.into()))
    }

    pub(crate) fn begin_import(&self, hash: &str, bytes: i64) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO import_job VALUES (?1,?2,?3,'pending')",
            params![id, hash, bytes],
        )?;
        Ok(id)
    }

    pub(crate) fn finish_import(&mut self, job: &str, title: &str, hash: &str, bytes: i64) -> Result<Book> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE import_job SET state='completed' WHERE id=?1 AND hash=?2 AND bytes=?3 AND state='pending'",
            params![job, hash, bytes],
        )?;
        if changed != 1 {
            return Err(Error::Integrity("import job mismatch".into()));
        }
        let existing = tx.query_row(&format!("{SELECT} WHERE e.asset_hash=?1"), [hash], book).optional()?;
        let result = if let Some(existing) = existing {
            if existing.bytes != bytes {
                return Err(Error::Integrity("asset length mismatch".into()));
            }
            existing
        } else {
            let work = Uuid::new_v4().to_string();
            let edition = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO asset VALUES (?1,?2)", params![hash, bytes])?;
            tx.execute("INSERT INTO work VALUES (?1,?2)", params![work, title])?;
            tx.execute("INSERT INTO edition VALUES (?1,?2,?3,'txt')", params![edition, work, hash])?;
            Book { edition_id: edition, title: title.into(), hash: hash.into(), bytes }
        };
        tx.commit()?;
        Ok(result)
    }
}
