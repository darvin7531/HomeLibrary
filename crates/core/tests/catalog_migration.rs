use homelibrary_core::Library;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use tempfile::tempdir;

#[test]
fn upgrade_v4_indexes_preserve_order_checkpoint_and_snapshot() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let source=dir.path().join("same.txt");
    let mut lib=Library::open(&root).unwrap();
    fs::write(&source,"first").unwrap();
    let first=lib.import_txt(&source).unwrap();
    let saved=lib.save_checkpoint(&first.edition_id,3,0).unwrap();
    fs::write(&source,"second").unwrap();
    lib.import_txt(&source).unwrap();
    let expected=lib.list().unwrap();
    let identity=lib.identity().unwrap();
    drop(lib);
    // Construct an exact pre-index fixture: migrations 005 through the current version are removed
    // from a disposable test DB. Production never performs a downgrade.
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DROP TABLE history_freeze; DROP TABLE history_draft; DROP TABLE history_local_request; DROP TABLE history_operation; DROP TABLE history_scope; DROP INDEX work_title_id; DROP INDEX edition_work_id_id;
        DELETE FROM migration WHERE version>=5; PRAGMA user_version=4; COMMIT;").unwrap();
    drop(db);
    let lib=Library::open(&root).unwrap();
    assert_eq!(lib.identity().unwrap(),identity);
    assert_eq!(lib.resume(&first.edition_id).unwrap(),saved);
    assert_eq!(lib.list().unwrap(),expected);
    assert_eq!(lib.list_page(None,128).unwrap().books,expected);
    drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),if cfg!(feature="long-lived-journal"){14}else{13});
    assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN ('work_title_id','edition_work_id_id')",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    drop(db);
    let snapshot=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(Library::verify_backup(&snapshot).unwrap().books,2);
    let old=Connection::open_with_flags(snapshot.join("library.db"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(old.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),4);
    drop(old);
    let restored=dir.path().join("restored");
    Library::restore_backup(&snapshot,&restored).unwrap();
    let copy=Library::open(restored).unwrap();
    assert_eq!(copy.list_page(None,128).unwrap().books,expected);
    assert_eq!(copy.resume(&first.edition_id).unwrap(),saved);
}
