use crate::{Error, Result};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MIGRATIONS: &[&str] = &[
    include_str!("../../../migrations/001_initial.sql"),
    include_str!("../../../migrations/002_import_recovery.sql"),
    include_str!("../../../migrations/003_durable_jobs.sql"),
    include_str!("../../../migrations/004_recovery_cursor.sql"),
    include_str!("../../../migrations/005_catalog_indexes.sql"),
    include_str!("../../../migrations/006_history_journal.sql"),
    include_str!("../../../migrations/007_history_local_requests.sql"),
    include_str!("../../../migrations/008_history_drafts.sql"),
    include_str!("../../../migrations/009_history_freeze.sql"),
    include_str!("../../../migrations/010_history_producer.sql"),
    include_str!("../../../migrations/011_mixed_journal.sql"),
    include_str!("../../../migrations/012_catalog_receipts.sql"),
    include_str!("../../../migrations/013_txt_catalog_link.sql"),
    #[cfg(feature = "long-lived-journal")]
    include_str!("../../../migrations/014_long_lived_journal.sql"),
];

pub(super) const CURRENT: i64 = MIGRATIONS.len() as i64;

// Validation never modifies the database, including old snapshots.
pub(super) fn validate(conn: &Connection) -> Result<i64> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if !(0..=CURRENT).contains(&version) {
        return Err(Error::Schema(format!("unknown user_version {version}")));
    }
    if version == 0 {
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [], |r| r.get(0),
        )?;
        if count != 0 {
            return Err(Error::Schema("unversioned nonempty database; refusing reset".into()));
        }
    } else {
        let count: i64 = conn.query_row("SELECT count(*) FROM migration", [], |r| r.get(0))?;
        if count != version {
            return Err(Error::Schema("migration ledger length mismatch".into()));
        }
        for (index, sql) in MIGRATIONS.iter().take(version as usize).enumerate() {
            let checksum: String = conn.query_row(
                "SELECT checksum FROM migration WHERE version=?1",
                [index as i64 + 1], |r| r.get(0),
            )?;
            if checksum != format!("{:x}", Sha256::digest(sql.as_bytes())) {
                return Err(Error::Schema("migration checksum mismatch".into()));
            }
        }
    }
    // A v14 marker is required for every expanded root and snapshot.
    // A v13 reader never reaches this check: it rejects user_version 14.
    if version >= 14 {
        let marker: (i64,i64,i64) = conn.query_row(
            "SELECT count(*),coalesce(min(singleton),0),coalesce(min(max_records),0) FROM journal_capacity_profile",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
            .map_err(|e| Error::Schema(format!("journal capacity marker unavailable: {e}")))?;
        if marker != (1,1,32768) {
            return Err(Error::Schema("invalid journal capacity marker".into()));
        }
    }
    Ok(version)
}

pub(super) fn apply(conn: &mut Connection) -> Result<()> {
    let version = validate(conn)?;
    if version < CURRENT {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let next = index as i64 + 1;
            tx.execute_batch(sql)?;
            if next == 1 {
                tx.execute(
                    "INSERT INTO identity VALUES (1,?1,?2,?3)",
                    params![Uuid::new_v4().to_string(), Uuid::new_v4().to_string(), Uuid::new_v4().to_string()],
                )?;
            }
            tx.execute("INSERT INTO migration VALUES (?1,?2)",
                params![next, format!("{:x}", Sha256::digest(sql.as_bytes()))])?;
            tx.pragma_update(None, "user_version", next)?;
        }
        let violation = {
            let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
            let mut rows = stmt.query([])?;
            rows.next()?.is_some()
        };
        if violation {
            return Err(Error::Integrity("foreign key violation during migration".into()));
        }
        // Verify the exact ledger and marker before committing the upgrade.
        validate(&tx)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(all(test,feature="long-lived-journal"))]
mod capacity_tests{
    use super::*;
    #[test]
    fn v14_marker_is_required_and_migration_is_idempotent(){
        let mut conn=Connection::open_in_memory().unwrap();
        conn.pragma_update(None,"foreign_keys","ON").unwrap();
        apply(&mut conn).unwrap();
        assert_eq!(validate(&conn).unwrap(),14);
        apply(&mut conn).unwrap();
        assert_eq!(validate(&conn).unwrap(),14);
        conn.execute("DELETE FROM journal_capacity_profile",[]).unwrap();
        assert!(matches!(validate(&conn),Err(Error::Schema(message)) if message.contains("invalid journal capacity marker")));
        assert!(apply(&mut conn).is_err());
        assert_eq!(conn.query_row("SELECT count(*) FROM journal_capacity_profile",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    #[test]
    fn altered_capacity_or_missing_migration_ledger_never_repaired(){
        let mut conn=Connection::open_in_memory().unwrap();
        apply(&mut conn).unwrap();
        conn.pragma_update(None,"ignore_check_constraints","ON").unwrap();
        conn.execute("UPDATE journal_capacity_profile SET max_records=4096",[]).unwrap();
        assert!(matches!(validate(&conn),Err(Error::Schema(message)) if message.contains("invalid journal capacity marker")));
        conn.execute("UPDATE journal_capacity_profile SET max_records=32768",[]).unwrap();
        conn.execute("DELETE FROM migration WHERE version=14",[]).unwrap();
        assert!(matches!(apply(&mut conn),Err(Error::Schema(message)) if message.contains("ledger length mismatch")));
        assert_eq!(conn.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),14);
    }
}
