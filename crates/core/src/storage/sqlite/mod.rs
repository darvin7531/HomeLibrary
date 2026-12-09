mod backup;
mod catalog;
mod imports;
mod jobs;
mod migrations;
mod progress;
mod recovery;
mod history;

use crate::{DiskPolicy, Error, Identity, Result};
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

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

    pub(crate) fn identity(&self) -> Result<Identity> {
        Ok(self.conn.query_row(
            "SELECT library_id, profile_id, origin_id FROM identity WHERE singleton=1",
            [],
            |r| Ok(Identity { library_id: r.get(0)?, profile_id: r.get(1)?, origin_id: r.get(2)? }),
        )?)
    }
}
