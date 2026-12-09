use homelibrary_core::{DurableJobState, Error, Library};
use rusqlite::Connection;
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

#[test]
fn rejected_catalog_commit_retains_published_bytes_and_existing_checkpoint(){
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let source=dir.path().join("original.txt");
    let next=dir.path().join("next.txt");
    fs::write(&source,"original").unwrap();
    fs::write(&next,"new unique text").unwrap();
    let id=Uuid::new_v4().to_string();
    let mut lib=Library::open(&root).unwrap();
    let original=lib.import_txt(&source).unwrap();
    let saved=lib.save_checkpoint(&original.edition_id,3,0).unwrap();
    lib.enqueue_import(&id,"Second").unwrap();
    drop(lib);
    // Isolated fixture: no Library is open while installing the failure.
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_edition BEFORE INSERT ON edition
        BEGIN SELECT RAISE(ABORT,'injected catalogue failure'); END;").unwrap();
    drop(db);
    let mut lib=Library::open(&root).unwrap();
    assert!(matches!(lib.execute_queued_import(&id,&next),Err(Error::Sqlite(_))));
    assert_eq!(lib.list().unwrap(),vec![original.clone()]);
    assert_eq!(lib.resume(&original.edition_id).unwrap(),saved);
    assert_eq!(lib.durable_job(&id).unwrap().state,DurableJobState::Interrupted);
    assert_eq!(fs::read_dir(root.join("objects")).unwrap().count(),2);
    assert_eq!(fs::read_dir(root.join("staging")).unwrap().count(),1);
    fs::remove_file(&next).unwrap();
    drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("DROP TRIGGER refuse_edition").unwrap();
    drop(db);
    let lib=Library::open(&root).unwrap();
    let job=lib.durable_job(&id).unwrap();
    assert_eq!(job.state,DurableJobState::Completed);
    assert_eq!(lib.read_text(&job.edition_id.unwrap()).unwrap(),"new unique text");
    assert_eq!(lib.list().unwrap().len(),2);
    assert_eq!(lib.resume(&original.edition_id).unwrap(),saved);
    assert_eq!(fs::read_dir(root.join("staging")).unwrap().count(),0);
    assert_eq!(lib.import_status().unwrap().len(),2);
}
