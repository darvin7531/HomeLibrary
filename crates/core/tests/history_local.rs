use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*};
use rusqlite::Connection;
use std::{collections::BTreeMap,fs,path::PathBuf,process::{Command,Stdio},thread,time::{Duration,Instant}};
use tempfile::tempdir;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn begin(profile:Uuid)->LocalHistoryCommand{
    LocalHistoryCommand::Record(Event::RunStarted{profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition:u(200),resource_hash:[7;32],byte_len:100}})
}
fn position(run:OpId,offset:u64)->LocalHistoryCommand{
    LocalHistoryCommand::Record(Event::PositionRecorded{run_start:run,session:u(300),byte_offset:offset,kind:PositionKind::Active,supersedes:None})
}
fn profile(lib:&Library)->Uuid{Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap()}

#[test]
fn local_receipts_retry_and_sequence_survive_restart(){
    let dir=tempdir().unwrap();
    let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
    let identity=h.identity().unwrap().wait().unwrap();
    let p=Uuid::parse_str(&identity.profile_id).unwrap();
    let scope=h.init_history().unwrap().wait().unwrap();
    let first=h.history_append(scope,u(1),begin(p)).unwrap().wait().unwrap();
    assert_eq!(first.id.origin,Uuid::parse_str(&identity.origin_id).unwrap());
    assert_eq!(first.id.seq,1);
    let next=h.history_append(scope,u(2),position(first.id,50)).unwrap().wait().unwrap();
    assert_eq!(next.id.seq,2);
    rt.shutdown().unwrap();
    let mut lib=Library::open(dir.path()).unwrap();
    assert_eq!(lib.history_append(scope,u(1),&begin(p)).unwrap(),first);
    assert_eq!(lib.history_append(scope,u(2),&position(first.id,50)).unwrap(),next);
    assert!(lib.history_append(scope,u(2),&position(first.id,51)).is_err());
    let third=lib.history_append(scope,u(3),&position(first.id,90)).unwrap();
    assert_eq!(third.id.seq,3);
    assert_eq!(lib.history_replay(scope).unwrap().frontier[&first.id.origin],3);
}

#[test]
fn invalid_command_does_not_consume_sequence_and_received_local_origin_is_blocked(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();
    let p=profile(&lib);let scope=lib.init_history().unwrap();
    let first=lib.history_append(scope,u(1),&begin(p)).unwrap();
    let mut forged=first.clone();forged.id.seq=2;
    assert!(lib.history_store(scope,&[encode_operation(&forged).unwrap()]).is_err());
    assert!(lib.history_append(scope,u(2),&position(first.id,101)).is_err());
    assert!(lib.history_append(scope,u(2),&begin(u(999))).is_err());
    let next=lib.history_append(scope,u(2),&position(first.id,80)).unwrap();
    assert_eq!(next.id.seq,2);
}

#[test]
fn receipt_insert_failure_rolls_back_operation_and_allows_retry(){
    let dir=tempdir().unwrap();let root=dir.path();
    let mut lib=Library::open(root).unwrap();let p=profile(&lib);let scope=lib.init_history().unwrap();
    let first=lib.history_append(scope,u(1),&begin(p)).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_receipt BEFORE INSERT ON history_local_request
        BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END;").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert!(lib.history_append(scope,u(2),&position(first.id,50)).is_err());
    assert_eq!(lib.history_records(scope).unwrap().len(),1);drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("DROP TRIGGER reject_receipt").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert_eq!(lib.history_append(scope,u(2),&position(first.id,50)).unwrap().id.seq,2);
}

#[test]
fn local_choice_revalidates_current_context_and_retry_is_idempotent(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();
    let p=profile(&lib);let scope=lib.init_history().unwrap();
    let first=lib.history_append(scope,u(1),&begin(p)).unwrap();
    let a=lib.history_append(scope,u(2),&position(first.id,50)).unwrap();
    let ops=|lib:&Library|lib.history_records(scope).unwrap().iter().map(|b|decode_operation(scope,b).unwrap()).collect::<Vec<_>>();
    let old=project_history(scope,ops(&lib),first.id).unwrap().choice_context;
    let mut remote=a.clone();remote.id=OpId{origin:u(400),seq:1};
    if let Event::PositionRecorded{byte_offset,session,..}=&mut remote.event{*byte_offset=90;*session=u(401);}
    lib.history_store(scope,&[encode_operation(&remote).unwrap()]).unwrap();
    assert!(lib.history_append(scope,u(3),&LocalHistoryCommand::Choose{expected:old,selected:a.id}).is_err());
    let current=project_history(scope,ops(&lib),first.id).unwrap().choice_context;
    let cmd=LocalHistoryCommand::Choose{expected:current,selected:a.id};
    let chosen=lib.history_append(scope,u(3),&cmd).unwrap();
    assert_eq!(chosen.id.seq,3);
    assert_eq!(lib.history_append(scope,u(3),&cmd).unwrap(),chosen);
    assert!(lib.history_append(scope,u(4),&LocalHistoryCommand::Record(chosen.event.clone())).is_err());
    assert_eq!(project_history(scope,ops(&lib),first.id).unwrap().recommendation,
        Recommendation::Auto{candidate:a.id,byte_offset:50,reason:ResumeReason::ExplicitChoice});
}

#[test]
fn restored_scope_cannot_author_and_new_scope_starts_at_one(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let snap=dir.path().join("snap");let target=dir.path().join("restore");
    let mut lib=Library::open(root).unwrap();let p=profile(&lib);let old=lib.init_history().unwrap();
    let first=lib.history_append(old,u(1),&begin(p)).unwrap();
    lib.backup(&snap).unwrap();Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(target).unwrap();
    assert_eq!(copy.history_records(old).unwrap(),vec![encode_operation(&first).unwrap()]);
    assert!(copy.history_append(old,u(1),&begin(p)).is_err());
    let new=copy.init_history().unwrap();let p=profile(&copy);
    let op=copy.history_append(new,u(1),&begin(p)).unwrap();
    assert_eq!(op.id.seq,1);assert_ne!(op.id.origin,first.id.origin);
}

#[test]
fn local_crash_child(){
    let Some(root)=std::env::var_os("HOMELIBRARY_LOCAL_HISTORY_CRASH") else{return};
    let root=PathBuf::from(root);
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();
    let p=Uuid::parse_str(&h.identity().unwrap().wait().unwrap().profile_id).unwrap();
    let first=h.history_append(scope,u(1),begin(p)).unwrap().wait().unwrap();
    assert_eq!(first.id.seq,1);
    fs::write(root.join("history-ready"),b"committed").unwrap();
    loop{thread::park();}
}

#[test]
fn acknowledged_operation_and_receipt_survive_process_kill(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");fs::create_dir(&root).unwrap();
    let mut child=Command::new(std::env::current_exe().unwrap()).args(["--exact","local_crash_child"])
        .env("HOMELIBRARY_LOCAL_HISTORY_CRASH",&root).stdout(Stdio::null()).spawn().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !root.join("history-ready").exists(){
        if child.try_wait().unwrap().is_some(){panic!("history child exited before acknowledgement");}
        if Instant::now()>=deadline{let _=child.kill();let _=child.wait();panic!("history child timeout");}
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();assert!(!child.wait().unwrap().success());
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();let p=profile(&lib);
    let first=lib.history_append(scope,u(1),&begin(p)).unwrap();
    assert_eq!(first.id.seq,1);assert_eq!(lib.history_records(scope).unwrap().len(),1);
    assert_eq!(lib.history_append(scope,u(2),&position(first.id,50)).unwrap().id.seq,2);
}

#[test]
fn v6_unreceipted_local_origin_is_preserved_but_not_adopted(){
    let dir=tempdir().unwrap();let root=dir.path();
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    let p=profile(&lib);let origin=Uuid::parse_str(&lib.identity().unwrap().origin_id).unwrap();drop(lib);
    let LocalHistoryCommand::Record(event)=begin(p) else{unreachable!()};
    let op=Operation{scope,id:OpId{origin,seq:1},schema:OP_SCHEMA,delivery:BTreeMap::new(),event};
    let record=encode_operation(&op).unwrap();
    use sha2::{Digest,Sha256};
    let digest:[u8;32]=Sha256::digest(&record).into();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DROP TABLE history_freeze; DROP TABLE history_draft; DROP TABLE history_local_request; DELETE FROM migration WHERE version>=7; PRAGMA user_version=6; COMMIT;").unwrap();
    db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,1,?4,?5)",
        rusqlite::params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),origin.as_bytes().as_slice(),&record,digest.as_slice()]).unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert_eq!(lib.history_records(scope).unwrap(),vec![record]);
    assert!(lib.history_append(scope,u(2),&position(op.id,50)).is_err());
    assert_eq!(lib.history_replay(scope).unwrap().frontier[&origin],1);
}
