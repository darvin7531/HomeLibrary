use super::Db;
use crate::{Checkpoint, Error, Result};
use rusqlite::{Connection,OptionalExtension, params};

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
        let draft:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM history_draft d JOIN history_scope s USING(library,epoch)
                WHERE s.active=1 AND d.edition_id=?1)",[id],|r|r.get(0))?;
        if draft{return Err(Error::Invalid("edition has an unpublished history draft".into()));}
        let managed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM history_producer p JOIN history_scope s USING(library,epoch) WHERE s.active=1 AND p.edition_id=?1)",[id],|r|r.get(0))?;
        if managed{return Err(Error::Invalid("edition requires fenced progress".into()));}
        let result=write_checkpoint(&tx,id,offset,expected)?;
        tx.commit()?;
        Ok(result)
    }
}

// Caller owns the transaction; this helper does not commit.
pub(super) fn write_checkpoint(conn:&Connection,id:&str,offset:i64,expected:i64)->Result<Checkpoint>{
        let actual: i64 = conn.query_row(
            "SELECT revision FROM checkpoint WHERE edition_id=?1", [id], |r| r.get(0),
        ).optional()?.unwrap_or(0);
        if actual != expected {
            return Err(Error::Conflict { expected, actual });
        }
        let revision = actual.checked_add(1).ok_or_else(|| Error::Integrity("checkpoint revision exhausted".into()))?;
        conn.execute(
            "INSERT INTO checkpoint VALUES (?1,?2,?3) ON CONFLICT(edition_id) DO UPDATE SET byte_offset=excluded.byte_offset,revision=excluded.revision",
            params![id, offset, revision],
        )?;
        Ok(Checkpoint { byte_offset: offset, revision })
}

impl crate::application::ports::CheckpointRepository for Db {
    fn lookup(&self,id:&str)->Result<crate::Book>{self.get(id)}
    fn load(&self,id:&str)->Result<Checkpoint>{self.checkpoint(id)}
    fn commit(&mut self,id:&str,offset:i64,expected_revision:i64)->Result<Checkpoint>{
        self.save(id,offset,expected_revision)
    }
}

#[cfg(test)]
mod fault_tests {
    use super::*;
    use crate::{DiskPolicy, application::ports::ImportIntent};
    use tempfile::tempdir;
    use uuid::Uuid;

    #[test]
    fn sqlite_rejected_checkpoint_keeps_previous_revision_and_is_retryable() {
        let dir=tempdir().unwrap();
        let path=dir.path().join("library.db");
        let mut db=Db::open(&path,false,DiskPolicy::default()).unwrap();
        let intent=ImportIntent { id:Uuid::new_v4().to_string(),hash:"a".repeat(64),bytes:10,
            title:Some("fixture".into()),stage_id:Some(Uuid::new_v4().to_string()) };
        db.begin_import(&intent).unwrap();
        let book=db.finish_import(&intent).unwrap();
        let saved=db.save(&book.edition_id,3,0).unwrap();
        // Test-only SQL fault; exercises the actual transaction rollback,
        // not an operating-system disk-full condition.
        db.conn.execute_batch("CREATE TEMP TRIGGER reject_checkpoint BEFORE UPDATE ON checkpoint
            BEGIN SELECT RAISE(ABORT,'injected checkpoint rejection'); END;").unwrap();
        assert!(matches!(db.save(&book.edition_id,5,1),Err(Error::Sqlite(_))));
        assert_eq!(db.checkpoint(&book.edition_id).unwrap(),saved);
        drop(db);
        let mut db=Db::open(&path,true,DiskPolicy::default()).unwrap();
        assert_eq!(db.checkpoint(&book.edition_id).unwrap(),saved);
        let retry=db.save(&book.edition_id,5,1).unwrap();
        assert_eq!(retry,Checkpoint { byte_offset:5,revision:2 });
    }
}
