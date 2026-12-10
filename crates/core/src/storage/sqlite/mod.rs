mod backup;
mod catalog;
mod imports;
mod jobs;
mod migrations;
mod progress;
mod recovery;
mod history;
mod shared_library;
mod transfer;

use crate::{DiskPolicy, Error, Identity, Result};
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

/// Connection-local observation, never persisted or compared across owners.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) struct ReadStamp {
    external:i64,
    own:u64,
}

pub(crate) struct Db {
    conn: Connection,
    draft_run_cache: Option<history::DraftRunCache>,
}

impl Db {
    pub(crate) fn open(path: &Path, initialized: bool, policy: DiskPolicy) -> Result<Self> {
        // Conservative floor: refuse older versions, even if a backport is patched.
        if rusqlite::version_number() < 3_051_003 {
            return Err(Error::Schema("SQLite 3.51.3 or later required".into()));
        }
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        if initialized {
            let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if version == 0 {
                return Err(Error::Integrity("initialized database lost its schema; restore required".into()));
            }
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        let version = migrations::validate(&conn)?;
        if version > 0 && version < migrations::CURRENT {
            // The caller holds the root lock and has created CAS directories.
            // No schema change is attempted until a complete verified snapshot exists.
            let root = path.parent().ok_or_else(|| Error::Invalid("database has no parent".into()))?;
            let old = Self { conn, draft_run_cache: None };
            super::backup::before_migration(&old, root, version, migrations::CURRENT, policy)?;
            conn = old.conn;
        }
        migrations::apply(&mut conn)?;
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Schema("WAL mode unavailable".into()));
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        Ok(Self { conn, draft_run_cache: None })
    }

    pub(crate) fn read_stamp(&self)->Result<ReadStamp>{
        // Outside a transaction on the single owner. data_version observes
        // other connections; total_changes also counts own DML and rolled
        // back DML conservatively. No proof survives a connection restart.
        if !self.conn.is_autocommit(){
            return Err(Error::Integrity("read observation requires autocommit".into()));
        }
        Ok(ReadStamp{external:self.conn.pragma_query_value(None,"data_version",|r|r.get(0))?,
            own:self.conn.total_changes()})
    }

    pub(crate) fn identity(&self) -> Result<Identity> {
        Ok(self.conn.query_row(
            "SELECT library_id, profile_id, origin_id FROM identity WHERE singleton=1",
            [],
            |r| Ok(Identity { library_id: r.get(0)?, profile_id: r.get(1)?, origin_id: r.get(2)? }),
        )?)
    }
}

#[cfg(test)]
mod read_stamp_tests{
    use super::*;
    #[test]
    fn read_stamp_detects_external_commit_own_commit_and_rollback(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("stamp.db");
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY, value INTEGER); INSERT INTO sample VALUES(1,1);").unwrap();
        let mut db=Db{conn,draft_run_cache:None};
        let a=db.read_stamp().unwrap();assert_eq!(a,db.read_stamp().unwrap());
        db.conn.execute("UPDATE sample SET value=2 WHERE id=1",[]).unwrap();
        let b=db.read_stamp().unwrap();assert_ne!(a,b);
        let tx=db.conn.transaction().unwrap();tx.execute("UPDATE sample SET value=3 WHERE id=1",[]).unwrap();tx.rollback().unwrap();
        let c=db.read_stamp().unwrap();assert_ne!(b,c);
        assert_eq!(db.conn.query_row("SELECT value FROM sample",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        let external=Connection::open(&path).unwrap();
        external.execute("UPDATE sample SET value=4 WHERE id=1",[]).unwrap();
        let d=db.read_stamp().unwrap();assert_ne!(c,d);
        assert_eq!(d,db.read_stamp().unwrap());
    }
}
