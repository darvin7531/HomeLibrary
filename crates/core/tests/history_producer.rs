use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*};
use rusqlite::Connection;
use sha2::{Digest,Sha256};
use std::{fs,path::Path};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn setup(root:&Path,source:&Path)->(Library,DraftWrite,ProducerClaim){
    let text=b"abcdefghij";fs::write(source,text).unwrap();
    let mut lib=Library::open(root).unwrap();
    let book=lib.import_txt(source).unwrap();
    let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let scope=lib.init_history().unwrap();
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition,resource_hash:Sha256::digest(text).into(),byte_len:10}
    })).unwrap();
    (lib,DraftWrite{scope,edition,run_start:run.id,session:u(200),byte_offset:5,expected_revision:0},
        ProducerClaim{scope,edition,run_start:run.id,session:u(200),expected_generation:0})
}
fn freeze(d:ProgressDraft)->FreezeDraft{FreezeDraft{request:u(2),expected:d,supersedes:None}}
#[test]
fn same_session_rotation_rejects_old_callback_even_with_current_revision(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w,mut claim)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.claim_history_producer(&claim).unwrap();
    assert_eq!(first.generation,1);
    let d=lib.save_fenced_checkpoint(&first,&w).unwrap();
    claim.expected_generation=1;
    let next=lib.claim_history_producer(&claim).unwrap();
    assert_eq!(next.generation,2);
    assert!(lib.claim_history_producer(&claim).is_err());
    w.expected_revision=1;w.byte_offset=7;
    assert!(lib.save_fenced_checkpoint(&first,&w).is_err());
    assert!(lib.freeze_fenced_draft(&first,&freeze(d.clone())).is_err());
    assert!(lib.save_history_checkpoint(&w).is_err());
    assert!(lib.freeze_history_draft(&freeze(d)).is_err());
    let saved=lib.save_fenced_checkpoint(&next,&w).unwrap();
    assert_eq!(saved.checkpoint.revision,2);
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(saved));
}
#[test]
fn switch_requires_freeze_and_blocks_all_unfenced_write_paths(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w,mut claim)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.claim_history_producer(&claim).unwrap();
    let d=lib.save_fenced_checkpoint(&first,&w).unwrap();
    claim.session=u(201);claim.expected_generation=1;
    assert!(lib.claim_history_producer(&claim).is_err());
    let cmd=freeze(d);
    let op=lib.freeze_fenced_draft(&first,&cmd).unwrap();
    assert_eq!(lib.freeze_fenced_draft(&first,&cmd).unwrap(),op);
    assert!(lib.save_checkpoint(&w.edition.to_string(),6,1).is_err());
    assert!(lib.history_append(w.scope,u(3),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:w.run_start,session:w.session,byte_offset:6,kind:PositionKind::Active,supersedes:Some(op.id)})).is_err());
    assert!(lib.history_append(w.scope,u(3),&LocalHistoryCommand::Record(Event::TraversalRecorded{
        run_start:w.run_start,session:w.session,interval:Interval{start:5,end:6},supersedes:Some(op.id)})).is_err());
    let second=lib.claim_history_producer(&claim).unwrap();
    w.expected_revision=1;w.session=claim.session;w.byte_offset=2;
    assert!(lib.save_fenced_checkpoint(&first,&w).is_err());
    assert!(lib.freeze_fenced_draft(&first,&cmd).is_err());
    assert_eq!(lib.save_fenced_checkpoint(&second,&w).unwrap().checkpoint.byte_offset,2);
}
#[test]
fn restart_preserves_fence_and_explicit_reclaim_invalidates_previous_token(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w,mut claim)=setup(&root,&dir.path().join("book.txt"));
    let old=lib.claim_history_producer(&claim).unwrap();drop(lib);
    let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    assert_eq!(h.history_producer(w.scope,w.edition).unwrap().wait().unwrap(),Some(old.clone()));
    claim.expected_generation=old.generation;
    let new=h.claim_history_producer(claim).unwrap().wait().unwrap();
    assert!(h.save_fenced_checkpoint(old,w.clone()).unwrap().wait().is_err());
    assert_eq!(h.save_fenced_checkpoint(new,w).unwrap().wait().unwrap().checkpoint.revision,1);
    rt.shutdown().unwrap();
}
#[test]
fn claim_transaction_failure_does_not_invalidate_current_producer(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w,mut claim)=setup(&root,&dir.path().join("book.txt"));
    let old=lib.claim_history_producer(&claim).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_rotation BEFORE UPDATE ON history_producer
        BEGIN SELECT RAISE(ABORT,'injected rotation failure'); END;").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();claim.expected_generation=1;
    assert!(lib.claim_history_producer(&claim).is_err());
    assert_eq!(lib.history_producer(w.scope,w.edition).unwrap(),Some(old.clone()));
    assert_eq!(lib.save_fenced_checkpoint(&old,&w).unwrap().checkpoint.revision,1);
}
#[test]
fn restore_archives_fence_and_draft_without_granting_write_access(){
    let dir=tempdir().unwrap();let (mut lib,w,claim)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let lease=lib.claim_history_producer(&claim).unwrap();
    let d=lib.save_fenced_checkpoint(&lease,&w).unwrap();
    let snap=dir.path().join("snap");let target=dir.path().join("restore");
    lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(target).unwrap();
    assert!(copy.history_producer(w.scope,w.edition).is_err());
    assert!(copy.claim_history_producer(&claim).is_err());
    assert!(copy.freeze_fenced_draft(&lease,&freeze(d.clone())).is_err());
    assert_eq!(copy.history_draft(w.scope,w.edition).unwrap(),Some(d));
    copy.backup(dir.path().join("second")).unwrap();
}
#[test]
fn v9_pending_draft_can_be_claimed_without_losing_position(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w,claim)=setup(&root,&dir.path().join("book.txt"));
    let d=lib.save_history_checkpoint(&w).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DELETE FROM migration WHERE version>=10; PRAGMA user_version=9; COMMIT;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(d.clone()));
    let lease=lib.claim_history_producer(&claim).unwrap();
    assert_eq!(lease.generation,1);
    assert_eq!(lib.freeze_fenced_draft(&lease,&freeze(d)).unwrap().id.seq,2);
    let snap=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    Library::verify_backup(snap).unwrap();
}
