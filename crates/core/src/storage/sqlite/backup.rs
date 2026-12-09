use super::{Db, migrations};
use crate::{Book, Error, Result};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;
use uuid::Uuid;

pub(crate) struct SnapshotContents {
    pub books: Vec<Book>,
    pub unfinished_imports: usize,
    pub quarantined_drafts:usize,
    pub quarantined_producers:usize,
}

impl Db {
    pub(crate) fn snapshot_size_estimate(&self) -> Result<u64> {
        let pages: i64 = self.conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let size: i64 = self.conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let pages = u64::try_from(pages).map_err(|_| Error::Integrity("negative page count".into()))?;
        let size = u64::try_from(size).map_err(|_| Error::Integrity("negative page size".into()))?;
        if size == 0 { return Err(Error::Integrity("zero page size".into())); }
        pages.checked_mul(size).ok_or_else(|| Error::Integrity("database size overflow".into()))
    }

    pub(crate) fn snapshot_database(&self, destination: &Path) -> Result<()> {
        let path = destination.to_str().ok_or_else(|| Error::Invalid("backup path must be UTF-8".into()))?;
        self.conn.execute("VACUUM INTO ?1", [path])?;
        std::fs::File::open(destination)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn inspect_snapshot(path: &Path) -> Result<SnapshotContents> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        // Snapshots are standalone, not a copied live WAL database.
        let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(Error::Integrity("snapshot must use standalone DELETE journal mode".into()));
        }
        let version = migrations::validate(&conn)?;
        if version == 0 {
            return Err(Error::Schema("uninitialized snapshot".into()));
        }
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
        let db = Self { conn, draft_run_cache: None };
        db.identity()?;
        if version>=6 {db.verify_history(version)?;}
        if version>=7 {db.verify_local_requests()?;}
        let quarantined_drafts=if version>=8 {db.verify_drafts()?}else{0};
        if version>=9 {db.verify_freezes()?;}
        let quarantined_producers=if version>=10 {db.verify_producers()?}else{0};
        if version>=12 {db.verify_catalog_requests()?;db.verify_catalog_author_inventory()?;}
        if version>=13 {db.verify_txt_links()?;}
        let mut unfinished: i64 = db.conn.query_row("SELECT count(*) FROM import_job WHERE state!='completed'", [], |r|r.get(0))?;
        if version >= 3 {
            let waiting: i64 = db.conn.query_row(
                "SELECT count(*) FROM durable_job j WHERE cancelled=0 AND NOT EXISTS (SELECT 1 FROM import_job i WHERE i.id=j.id)",
                [],|r|r.get(0))?;
            unfinished = unfinished.checked_add(waiting).ok_or_else(|| Error::Integrity("job count overflow".into()))?;
        }
        Ok(SnapshotContents {
            books: db.list()?,
            quarantined_drafts,quarantined_producers,
            unfinished_imports: usize::try_from(unfinished).map_err(|_| Error::Integrity("invalid job count".into()))?,
        })
    }

    pub(crate) fn reset_snapshot_identity(path: &Path) -> Result<()> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let version = migrations::validate(&conn)?;
        let tx = conn.transaction()?;
        if version >= 4 {
            let changed = tx.execute("UPDATE recovery_cursor SET last_import_id=NULL WHERE singleton=1",[])?;
            if changed != 1 {
                return Err(Error::Integrity("snapshot recovery cursor missing".into()));
            }
        }
        if version>=6 {
            // Preserve historical bytes under their original identities. The
            // restored isolated library must never append to the old scope.
            tx.execute("UPDATE history_scope SET active=0 WHERE active=1",[])?;
        }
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

impl crate::application::ports::SnapshotSource for Db {
    fn size_estimate(&self)->Result<u64>{self.snapshot_size_estimate()}
    fn capture_database(&self,destination:&Path)->Result<()>{self.snapshot_database(destination)}
}
