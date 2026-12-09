use super::{Db, ImportIntent};
use crate::Error;
use rusqlite::ErrorCode;
use tempfile::tempdir;
use uuid::Uuid;

fn intent(hash: char, title: String) -> ImportIntent {
    ImportIntent {
        id: Uuid::new_v4().to_string(),
        hash: hash.to_string().repeat(64),
        bytes: 5,
        title: Some(title),
        stage_id: Some(Uuid::new_v4().to_string()),
    }
}

#[test]
fn sqlite_full_does_not_commit_partial_import() {
    // Storage transaction fixture, not a physical disk or CAS test.
    let dir = tempdir().unwrap();
    let mut db = Db::open(&dir.path().join("library.db"), false, crate::DiskPolicy::default()).unwrap();
    let first = intent('a', "Existing".into());
    db.begin_import(&first).unwrap();
    let book = db.finish_import(&first).unwrap();
    let checkpoint = db.save(&book.edition_id, 3, 0).unwrap();
    // The intent itself is durable before restricting further DB allocation.
    // Copying this title into the work table requires new overflow pages.
    let second = intent('b', "x".repeat(256 * 1024));
    db.begin_import(&second).unwrap();
    let pages: i64 = db.conn.pragma_query_value(None, "page_count", |r| r.get(0)).unwrap();
    db.conn.pragma_update(None, "max_page_count", pages).unwrap();
    let error = db.finish_import(&second).unwrap_err();
    assert!(matches!(error, Error::Sqlite(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::DiskFull));
    assert_eq!(db.list().unwrap(), vec![book.clone()]);
    assert_eq!(db.checkpoint(&book.edition_id).unwrap(), checkpoint);
    let status = db.import_status().unwrap();
    assert_eq!(status[1].state, "pending");
    let orphan: i64 = db.conn.query_row("SELECT count(*) FROM asset WHERE hash=?1", [&second.hash], |r| r.get(0)).unwrap();
    assert_eq!(orphan, 0);
    // Capacity restored: retry the same durable intent, not a new job.
    db.conn.pragma_update(None, "max_page_count", pages + 1024).unwrap();
    db.finish_import(&second).unwrap();
    assert_eq!(db.list().unwrap().len(), 2);
    assert_eq!(db.import_status().unwrap()[1].state, "completed");
}
