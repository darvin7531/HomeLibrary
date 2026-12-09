use homelibrary_core::{Error, Library};
use std::fs;
use tempfile::tempdir;

#[test]
fn import_restart_checkpoint_and_independent_roots() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("sample.txt");
    fs::write(&source, "Hello, мир!").unwrap();
    let root = dir.path().join("first");
    let mut lib = Library::open(&root).unwrap();
    let identity = lib.identity().unwrap();
    let book = lib.import_txt(&source).unwrap();
    assert_eq!(lib.import_txt(&source).unwrap(), book);
    assert_eq!(lib.list().unwrap().len(), 1);
    assert_eq!(lib.read_text(&book.edition_id).unwrap(), "Hello, мир!");
    assert_eq!(lib.save_checkpoint(&book.edition_id, 7, 0).unwrap().revision, 1);
    assert!(matches!(lib.save_checkpoint(&book.edition_id, 8, 1), Err(Error::Invalid(_))));
    assert!(matches!(lib.save_checkpoint(&book.edition_id, 9, 0), Err(Error::Conflict { .. })));
    assert!(matches!(Library::open(&root), Err(Error::Busy)));
    drop(lib);
    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.identity().unwrap(), identity);
    assert_eq!(lib.resume(&book.edition_id).unwrap().byte_offset, 7);
    assert!(lib.verify().unwrap()[0].valid);
    let other = Library::open(dir.path().join("second")).unwrap();
    assert_ne!(other.identity().unwrap(), identity);
    assert!(other.list().unwrap().is_empty());
    assert_eq!(fs::read_to_string(source).unwrap(), "Hello, мир!");
}

#[test]
fn missing_and_corrupt_blobs_do_not_erase_catalogue() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    let src = dir.path().join("book.txt");
    fs::write(&src, "hello").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(&src).unwrap();
    let object = root.join("objects").join(&book.hash);
    fs::write(&object, "wrong").unwrap();
    assert!(!lib.verify().unwrap()[0].valid);
    assert!(lib.import_txt(&src).is_err());
    assert_eq!(fs::read_to_string(&object).unwrap(), "wrong");
    fs::remove_file(object).unwrap();
    assert!(!lib.verify().unwrap()[0].valid);
    assert_eq!(lib.list().unwrap().len(), 1);
    assert_eq!(lib.import_txt(&src).unwrap(), book);
    assert!(lib.verify().unwrap()[0].valid);
}

#[test]
fn rejects_invalid_text_and_unknown_schema() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("bad.txt");
    fs::write(&src, [0xff]).unwrap();
    let root = dir.path().join("root");
    let mut lib = Library::open(&root).unwrap();
    assert!(matches!(lib.import_txt(&src), Err(Error::Invalid(_))));
    assert!(lib.list().unwrap().is_empty());
    drop(lib);
    let db = rusqlite::Connection::open(root.join("library.db")).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    drop(db);
    assert!(matches!(Library::open(&root), Err(Error::Schema(_))));
}

#[test]
fn interrupted_import_is_retained_and_retryable() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    let src = dir.path().join("book.txt");
    fs::write(&src, "hello").unwrap();
    drop(Library::open(&root).unwrap());
    let db = rusqlite::Connection::open(root.join("library.db")).unwrap();
    db.execute("INSERT INTO import_job(id,hash,bytes,state) VALUES ('old',?1,5,'pending')", ["a".repeat(64)]).unwrap();
    drop(db);
    let mut lib = Library::open(&root).unwrap();
    assert!(lib.list().unwrap().is_empty());
    lib.import_txt(&src).unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(root.join("library.db")).unwrap();
    let state: String = db.query_row("SELECT state FROM import_job WHERE id='old'", [], |r| r.get(0)).unwrap();
    assert_eq!(state, "interrupted");
}

#[test]
fn missing_database_does_not_initialize_over_existing_library() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    let lib = Library::open(&root).unwrap();
    drop(lib);
    fs::remove_file(root.join("library.db")).unwrap();
    assert!(matches!(Library::open(&root), Err(Error::Integrity(_))));
    assert!(!root.join("library.db").exists());
}

#[test]
fn initialized_empty_database_is_not_reset() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    drop(Library::open(&root).unwrap());
    fs::write(root.join("library.db"), []).unwrap();
    assert!(matches!(Library::open(&root), Err(Error::Integrity(_))));
}
