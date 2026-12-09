use super::Db;
use crate::{Checkpoint, Error, Result};
use rusqlite::{OptionalExtension, params};

impl Db {
    pub(crate) fn checkpoint(&self, id: &str) -> Result<Checkpoint> {
        self.get(id)?;
        Ok(self.conn.query_row(
            "SELECT byte_offset,revision FROM checkpoint WHERE edition_id=?1",
            [id],
            |r| Ok(Checkpoint { byte_offset: r.get(0)?, revision: r.get(1)? }),
        ).optional()?.unwrap_or(Checkpoint { byte_offset: 0, revision: 0 }))
    }

    pub(crate) fn save(&mut self, id: &str, offset: i64, expected: i64) -> Result<Checkpoint> {
        let tx = self.conn.transaction()?;
        let actual: i64 = tx.query_row(
            "SELECT revision FROM checkpoint WHERE edition_id=?1", [id], |r| r.get(0),
        ).optional()?.unwrap_or(0);
        if actual != expected {
            return Err(Error::Conflict { expected, actual });
        }
        let revision = actual.checked_add(1).ok_or_else(|| Error::Integrity("checkpoint revision exhausted".into()))?;
        tx.execute(
            "INSERT INTO checkpoint VALUES (?1,?2,?3) ON CONFLICT(edition_id) DO UPDATE SET byte_offset=excluded.byte_offset,revision=excluded.revision",
            params![id, offset, revision],
        )?;
        tx.commit()?;
        Ok(Checkpoint { byte_offset: offset, revision })
    }
}
