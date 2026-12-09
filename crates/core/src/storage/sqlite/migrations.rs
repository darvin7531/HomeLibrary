use crate::{Error, Result};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const V1: &str = include_str!("../../../migrations/001_initial.sql");

pub(super) fn apply(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let checksum = format!("{:x}", Sha256::digest(V1.as_bytes()));
    match version {
        0 => {
            let count: i64 = conn.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )?;
            if count != 0 {
                return Err(Error::Schema("unversioned nonempty database; refusing reset".into()));
            }
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(V1)?;
            tx.execute(
                "INSERT INTO identity VALUES (1,?1,?2,?3)",
                params![Uuid::new_v4().to_string(), Uuid::new_v4().to_string(), Uuid::new_v4().to_string()],
            )?;
            tx.execute("INSERT INTO migration VALUES (1,?1)", [&checksum])?;
            tx.pragma_update(None, "user_version", 1)?;
            tx.commit()?;
        }
        1 => {
            let stored: String = conn.query_row("SELECT checksum FROM migration WHERE version=1", [], |r| r.get(0))?;
            if stored != checksum {
                return Err(Error::Schema("migration checksum mismatch".into()));
            }
        }
        _ => return Err(Error::Schema(format!("unknown user_version {version}"))),
    }
    Ok(())
}
