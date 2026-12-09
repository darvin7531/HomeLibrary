use homelibrary_core::{Book,Library,Runtime,RuntimeConfig,history::*};
use rusqlite::Connection;
use sha2::{Digest,Sha256};
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
const TEXT:&str="aмир hello";
fn setup(lib:&mut Library,path:&std::path::Path)->(Book,DraftWrite){
    fs::write(path,TEXT).unwrap();
    let book=lib.import_txt(path).unwrap();
    let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let scope=lib.init_history().unwrap();
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition,resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:TEXT.len() as u64}
    })).unwrap();
    (book,DraftWrite{scope,edition,run_start:run.id,session:u(200),byte_offset:3,expected_revision:0})
}

#[test]
fn coalesced_checkpoint_and_draft_survive_restart_without_new_operations(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();let (book,mut w)=setup(&mut lib,&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    assert_eq!(lib.resume(&book.edition_id).unwrap(),first.checkpoint);
    w.byte_offset=5;w.expected_revision=1;
    let last=lib.save_history_checkpoint(&w).unwrap();
    assert_eq!(last.checkpoint.revision,2);
    assert_eq!(lib.history_records(w.scope).unwrap().len(),1);drop(lib);
    let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    assert_eq!(h.history_draft(w.scope,w.edition).unwrap().wait().unwrap(),Some(last));
    w.byte_offset=7;w.expected_revision=2;
    let next=h.save_history_checkpoint(w.clone()).unwrap().wait().unwrap();
    assert_eq!(h.resume(book.edition_id).unwrap().wait().unwrap(),next.checkpoint);
    assert_eq!(h.history_records(w.scope).unwrap().wait().unwrap().len(),1);
    rt.shutdown().unwrap();
}

#[test]
fn invalid_offsets_stale_revision_session_switch_and_bypass_are_rejected(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path().join("live")).unwrap();
    let (book,mut w)=setup(&mut lib,&dir.path().join("book.txt"));
    w.byte_offset=2;assert!(lib.save_history_checkpoint(&w).is_err());
    w.byte_offset=3;let saved=lib.save_history_checkpoint(&w).unwrap();
    w.byte_offset=5;assert!(lib.save_history_checkpoint(&w).is_err());
    w.expected_revision=1;w.session=u(201);assert!(lib.save_history_checkpoint(&w).is_err());
    w.session=u(200);w.byte_offset=1;assert!(lib.save_history_checkpoint(&w).is_err());
    assert!(lib.save_checkpoint(&book.edition_id,5,1).is_err());
    assert!(lib.history_append(w.scope,u(2),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:w.run_start,session:w.session,byte_offset:5,kind:PositionKind::Active,supersedes:None})).is_err());
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(saved.clone()));
    assert_eq!(lib.resume(&book.edition_id).unwrap(),saved.checkpoint);
}

#[test]
fn draft_insert_failure_rolls_back_checkpoint_and_retry_succeeds(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();let (book,w)=setup(&mut lib,&dir.path().join("book.txt"));drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_draft BEFORE INSERT ON history_draft
        BEGIN SELECT RAISE(ABORT,'injected draft failure'); END;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();
    assert!(lib.save_history_checkpoint(&w).is_err());
    assert_eq!(lib.resume(&book.edition_id).unwrap().revision,0);
    assert!(lib.history_draft(w.scope,w.edition).unwrap().is_none());drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("DROP TRIGGER reject_draft").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert_eq!(lib.save_history_checkpoint(&w).unwrap().checkpoint.revision,1);
}

#[test]
fn restored_unpublished_draft_is_read_only_and_checkpoint_remains_usable(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let snap=dir.path().join("snapshot");let restored=dir.path().join("restored");
    let mut lib=Library::open(root).unwrap();let (book,w)=setup(&mut lib,&dir.path().join("book.txt"));
    let draft=lib.save_history_checkpoint(&w).unwrap();
    lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    Library::restore_backup(&snap,&restored).unwrap();
    let mut copy=Library::open(restored).unwrap();
    assert_eq!(copy.history_draft(w.scope,w.edition).unwrap(),Some(draft.clone()));
    assert_eq!(copy.resume(&book.edition_id).unwrap(),draft.checkpoint);
    let mut retry=w.clone();retry.expected_revision=1;retry.byte_offset=5;
    assert!(copy.save_history_checkpoint(&retry).is_err());
    assert_eq!(copy.save_checkpoint(&book.edition_id,5,1).unwrap().revision,2);
    assert_eq!(copy.history_draft(w.scope,w.edition).unwrap(),Some(draft));
    copy.backup(dir.path().join("second-snapshot")).unwrap();
}

#[test]
fn draft_rejects_mismatched_run_coordinates(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path().join("live")).unwrap();
    let (book,mut w)=setup(&mut lib,&dir.path().join("book.txt"));
    let p=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let other=lib.history_append(w.scope,u(2),&LocalHistoryCommand::Record(Event::RunStarted{
        profile:p,run:u(101),kind:RunKind::Initial,
        space:TextSpace{edition:w.edition,resource_hash:[0;32],byte_len:TEXT.len() as u64}
    })).unwrap();
    w.run_start=other.id;
    assert!(lib.save_history_checkpoint(&w).is_err());
    assert_eq!(lib.resume(&book.edition_id).unwrap().revision,0);
}

#[test]
fn upgrade_v7_preserves_journal_and_checkpoint(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();let (book,w)=setup(&mut lib,&dir.path().join("book.txt"));
    let saved=lib.save_checkpoint(&book.edition_id,3,0).unwrap();
    let records=lib.history_records(w.scope).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DROP TABLE history_freeze; DROP TABLE history_draft; DELETE FROM migration WHERE version>=8; PRAGMA user_version=7; COMMIT;").unwrap();drop(db);
    let lib=Library::open(&root).unwrap();
    assert_eq!(lib.history_records(w.scope).unwrap(),records);
    assert_eq!(lib.resume(&book.edition_id).unwrap(),saved);
    assert!(lib.history_draft(w.scope,w.edition).unwrap().is_none());
    let snapshot=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(Library::verify_backup(snapshot).unwrap().books,1);
}
