use super::{Db, migrations};
use crate::{Book, Error, Result};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;
use uuid::Uuid;

impl Db {
    pub(crate) fn snapshot_database(&self, destination: &Path) -> Result<()> {
        let path = destination.to_str().ok_or_else(|| Error::Invalid("backup path must be UTF-8".into()))?;
        self.conn.execute("VACUUM INTO ?1", [path])?;
        std::fs::File::open(destination)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn inspect_snapshot(path: &Path) -> Result<Vec<Book>> {
        let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        // Snapshots are standalone, not a copied live WAL database.
        let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(Error::Integrity("snapshot must use standalone DELETE journal mode".into()));
        }
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != 2 {
            return Err(Error::Schema(format!("unsupported snapshot schema {version}")));
        }
        // At schema v2 apply only checks the migration ledger.
        migrations::apply(&mut conn)?;
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(Error::Integrity(format!("snapshot SQLite: {integrity}")));
        }
        {
            let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
            if stmt.query([])?.next()?.is_some() {
                return Err(Error::Integrity("snapshot foreign key violation".into()));
            }
        }
        let db = Self { conn };
        db.identity()?;
        db.list()
    }

    pub(crate) fn reset_snapshot_identity(path: &Path) -> Result<()> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE identity SET library_id=?1,profile_id=?2,origin_id=?3 WHERE singleton=1",
            params![Uuid::new_v4().to_string(), Uuid::new_v4().to_string(), Uuid::new_v4().to_string()],
        )?;
        if changed != 1 {
            return Err(Error::Integrity("snapshot identity missing".into()));
        }
        tx.commit()?;
        conn.close().map_err(|(_, e)| e)?;
        std::fs::File::open(path)?.sync_all()?;
        Ok(())
    }
}
