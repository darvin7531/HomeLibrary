use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*};
use rusqlite::Connection;
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},process::{Command,Stdio},thread,time::{Duration,Instant}};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn setup(root:&Path,source:&Path)->(Library,DraftWrite){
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
    (lib,DraftWrite{scope,edition,run_start:run.id,session:u(200),byte_offset:5,expected_revision:0})
}
fn freeze(expected:ProgressDraft,n:u128,supersedes:Option<OpId>)->FreezeDraft{
    FreezeDraft{request:u(n),expected,supersedes}
}
#[test]
fn freeze_is_idempotent_and_rewind_keeps_explicit_lineage(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    let command=freeze(first.clone(),2,None);
    let p=lib.freeze_history_draft(&command).unwrap();
    assert_eq!(p.id.seq,2);
    assert_eq!(lib.resume(&w.edition.to_string()).unwrap(),first.checkpoint);
    assert!(lib.history_draft(w.scope,w.edition).unwrap().is_none());
    w.byte_offset=3;w.expected_revision=1;
    let newer=lib.save_history_checkpoint(&w).unwrap();
    assert_eq!(lib.freeze_history_draft(&command).unwrap(),p);
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(newer.clone()));
    assert!(lib.freeze_history_draft(&freeze(newer.clone(),3,None)).is_err());
    let q=lib.freeze_history_draft(&freeze(newer,3,Some(p.id))).unwrap();
    assert_eq!(q.id.seq,3);
    let ops=lib.history_replay(w.scope).unwrap().accepted.into_values();
    let h=project_history(w.scope,ops,w.run_start).unwrap();
    assert!(h.coverage.is_empty());assert_eq!(h.candidates.len(),1);
    assert_eq!(h.candidates[0].id,q.id);assert_eq!(h.candidates[0].offset,3);
    assert!(h.candidates[0].conflicting_lineage);
}
#[test]
fn stale_version_and_request_collision_do_not_consume_draft(){
    let dir=tempdir().unwrap();let (mut lib,mut w)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    w.byte_offset=7;w.expected_revision=1;
    let second=lib.save_history_checkpoint(&w).unwrap();
    assert!(lib.freeze_history_draft(&freeze(first,2,None)).is_err());
    assert!(lib.freeze_history_draft(&freeze(second.clone(),1,None)).is_err());
    let op=lib.freeze_history_draft(&freeze(second.clone(),2,None)).unwrap();
    let mut wrong=second;wrong.checkpoint.revision+=1;
    assert!(lib.freeze_history_draft(&freeze(wrong,2,None)).is_err());
    assert!(lib.history_append(w.scope,u(2),&LocalHistoryCommand::Record(op.event)).is_err());
    assert_eq!(lib.history_records(w.scope).unwrap().len(),2);
}
#[test]
fn injected_freeze_receipt_failure_rolls_back_delete_and_operation(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w)=setup(&root,&dir.path().join("book.txt"));
    let draft=lib.save_history_checkpoint(&w).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_freeze BEFORE INSERT ON history_freeze
        BEGIN SELECT RAISE(ABORT,'injected freeze failure'); END;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();let command=freeze(draft.clone(),2,None);
    assert!(lib.freeze_history_draft(&command).is_err());
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(draft.clone()));
    assert_eq!(lib.resume(&w.edition.to_string()).unwrap(),draft.checkpoint);
    assert_eq!(lib.history_records(w.scope).unwrap().len(),1);drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("DROP TRIGGER reject_freeze").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert_eq!(lib.freeze_history_draft(&command).unwrap().id.seq,2);
}
#[test]
fn session_transition_after_freeze_and_backup_archive(){
    let dir=tempdir().unwrap();let (mut lib,mut w)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    let cmd=freeze(first,2,None);let old=lib.freeze_history_draft(&cmd).unwrap();
    w.session=u(201);w.byte_offset=1;w.expected_revision=1;
    let new=lib.save_history_checkpoint(&w).unwrap();
    assert_eq!(lib.freeze_history_draft(&cmd).unwrap(),old);
    let snap=dir.path().join("snap");lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    let target=dir.path().join("restored");Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(target).unwrap();
    assert_eq!(copy.history_draft(w.scope,w.edition).unwrap(),Some(new));
    assert!(copy.freeze_history_draft(&cmd).is_err());
    assert_eq!(copy.history_records(w.scope).unwrap().len(),2);
}
#[test]
fn freeze_crash_child(){
    let Some(root)=std::env::var_os("HOMELIBRARY_FREEZE_CRASH") else{return};
    let root=PathBuf::from(root);
    let (mut lib,w)=setup(&root,&root.parent().unwrap().join("book.txt"));
    let draft=lib.save_history_checkpoint(&w).unwrap();
    if std::env::var_os("HOMELIBRARY_FREEZE_BEFORE").is_some(){
        // Keep the actual owner and SQLite connection alive. No graceful
        // close, freeze or artificial rollback before the parent kills us.
        fs::write(root.join("freeze-ready"),b"draft").unwrap();
        loop{thread::park();}
    }
    drop(lib);
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    assert_eq!(rt.handle().freeze_history_draft(freeze(draft,2,None)).unwrap().wait().unwrap().id.seq,2);
    fs::write(root.join("freeze-ready"),b"committed").unwrap();
    loop{thread::park();}
}
#[test]
fn durable_draft_survives_process_kill_before_freeze(){
    use std::os::unix::process::ExitStatusExt;
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut child=Command::new(std::env::current_exe().unwrap()).args(["--exact","freeze_crash_child"])
        .env("HOMELIBRARY_FREEZE_CRASH",&root).env("HOMELIBRARY_FREEZE_BEFORE","1")
        .stdout(Stdio::null()).spawn().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !root.join("freeze-ready").exists(){
        if child.try_wait().unwrap().is_some(){panic!("freeze child exited early");}
        if Instant::now()>=deadline{let _=child.kill();let _=child.wait();panic!("freeze child timeout");}
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();assert_eq!(child.wait().unwrap().signal(),Some(9));
    assert_eq!(fs::read(root.join("freeze-ready")).unwrap(),b"draft");
    let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
    let book=lib.list().unwrap().remove(0);let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let records=lib.history_records(scope).unwrap();assert_eq!(records.len(),1);
    let run=*lib.history_replay(scope).unwrap().accepted.keys().next().unwrap();
    let draft=lib.history_draft(scope,edition).unwrap().unwrap();
    assert_eq!(draft.run_start,run);assert_eq!(draft.session,u(200));
    assert_eq!(draft.checkpoint.byte_offset,5);assert_eq!(draft.checkpoint.revision,1);
    assert_eq!(lib.resume(&book.edition_id).unwrap(),draft.checkpoint);
    let command=freeze(draft,2,None);
    let op=lib.freeze_history_draft(&command).unwrap();assert_eq!(op.id.seq,2);
    assert_eq!(lib.freeze_history_draft(&command).unwrap(),op);
    assert!(lib.history_draft(scope,edition).unwrap().is_none());
    let after=lib.history_records(scope).unwrap();assert_eq!(after.len(),2);
    assert_eq!(after[0],records[0]);
}
#[test]
fn acknowledged_freeze_survives_process_kill(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut child=Command::new(std::env::current_exe().unwrap()).args(["--exact","freeze_crash_child"])
        .env("HOMELIBRARY_FREEZE_CRASH",&root).env_remove("HOMELIBRARY_FREEZE_BEFORE").stdout(Stdio::null()).spawn().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !root.join("freeze-ready").exists(){
        if child.try_wait().unwrap().is_some(){panic!("freeze child exited early");}
        if Instant::now()>=deadline{let _=child.kill();let _=child.wait();panic!("freeze child timeout");}
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();assert!(!child.wait().unwrap().success());
    let mut lib=Library::open(root).unwrap();
    let scope=lib.init_history().unwrap();let book=lib.list().unwrap().remove(0);
    let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let state=lib.history_replay(scope).unwrap();let run=*state.accepted.keys().next().unwrap();
    let draft=ProgressDraft{scope,edition,run_start:run,session:u(200),checkpoint:lib.resume(&book.edition_id).unwrap()};
    assert!(lib.history_draft(scope,edition).unwrap().is_none());
    assert_eq!(lib.freeze_history_draft(&freeze(draft,2,None)).unwrap().id.seq,2);
    assert_eq!(lib.history_records(scope).unwrap().len(),2);
}
#[test]
fn v8_pending_draft_survives_migration_and_can_freeze(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w)=setup(&root,&dir.path().join("book.txt"));let draft=lib.save_history_checkpoint(&w).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DROP TABLE history_freeze; DELETE FROM migration WHERE version>=9; PRAGMA user_version=8; COMMIT;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(draft.clone()));
    assert_eq!(lib.freeze_history_draft(&freeze(draft,2,None)).unwrap().id.seq,2);
    let snapshot=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    Library::verify_backup(snapshot).unwrap();
}

#[test]
fn accepted_remote_supersession_changes_local_freeze_predecessor(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    let old=lib.freeze_history_draft(&freeze(first,2,None)).unwrap();
    let remote=Operation{scope:w.scope,id:OpId{origin:u(300),seq:1},schema:OP_SCHEMA,
        delivery:Default::default(),event:Event::PositionRecorded{run_start:w.run_start,
            session:w.session,byte_offset:6,kind:PositionKind::Active,supersedes:Some(old.id)}};
    lib.history_store(w.scope,&[encode_operation(&remote).unwrap()]).unwrap();
    w.expected_revision=1;w.byte_offset=7;
    let next=lib.save_history_checkpoint(&w).unwrap();
    assert!(lib.freeze_history_draft(&freeze(next.clone(),3,Some(old.id))).is_err());
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(next.clone()));
    let fresh=lib.freeze_history_draft(&freeze(next,3,None)).unwrap();
    let view=project_history(w.scope,lib.history_replay(w.scope).unwrap().accepted.into_values(),w.run_start).unwrap();
    assert_eq!(view.candidates.len(),2);
    assert!(view.candidates.iter().any(|c|c.id==remote.id));
    assert!(view.candidates.iter().any(|c|c.id==fresh.id));
}

#[test]
fn pending_remote_supersession_does_not_change_accepted_predecessor(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_history_checkpoint(&w).unwrap();
    let old=lib.freeze_history_draft(&freeze(first,2,None)).unwrap();
    let remote=Operation{scope:w.scope,id:OpId{origin:u(300),seq:2},schema:OP_SCHEMA,
        delivery:Default::default(),event:Event::PositionRecorded{run_start:w.run_start,
            session:w.session,byte_offset:6,kind:PositionKind::Active,supersedes:Some(old.id)}};
    lib.history_store(w.scope,&[encode_operation(&remote).unwrap()]).unwrap();
    assert!(lib.history_replay(w.scope).unwrap().pending.contains_key(&remote.id));
    w.expected_revision=1;w.byte_offset=7;
    let next=lib.save_history_checkpoint(&w).unwrap();
    assert!(lib.freeze_history_draft(&freeze(next.clone(),3,None)).is_err());
    let fresh=lib.freeze_history_draft(&freeze(next,3,Some(old.id))).unwrap();
    let state=lib.history_replay(w.scope).unwrap();
    assert!(state.accepted.contains_key(&fresh.id));
    assert!(state.pending.contains_key(&remote.id));
}

#[test]
fn post_delete_journal_validation_still_rolls_back_corruption(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,w)=setup(&root,&dir.path().join("book.txt"));
    let draft=lib.save_history_checkpoint(&w).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER damage_after_delete AFTER DELETE ON history_draft
        BEGIN UPDATE history_operation SET digest=zeroblob(32); END;").unwrap();drop(db);
    let cmd=freeze(draft.clone(),2,None);
    assert!(lib.freeze_history_draft(&cmd).is_err());
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(draft));
    assert_eq!(lib.history_replay(w.scope).unwrap().accepted.len(),1);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("DROP TRIGGER damage_after_delete").unwrap();drop(db);
    assert_eq!(lib.freeze_history_draft(&cmd).unwrap().id.seq,2);
}
