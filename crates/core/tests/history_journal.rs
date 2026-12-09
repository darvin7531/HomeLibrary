use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*};
use std::{collections::BTreeMap,fs};
use tempfile::tempdir;
use uuid::Uuid;
use rusqlite::Connection;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(n:u128,s:u64)->OpId{OpId{origin:u(n),seq:s}}
fn start(scope:Scope,key:OpId)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::RunStarted{
        profile:u(3),run:u(4),kind:RunKind::Initial,space:TextSpace{edition:u(5),resource_hash:[7;32],byte_len:100}}}
}
fn pos(scope:Scope,key:OpId,offset:u64)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::PositionRecorded{
        run_start:id(10,1),session:u(6),byte_offset:offset,kind:PositionKind::Active,supersedes:None}}
}
fn bytes(op:Operation)->Vec<u8>{encode_operation(&op).unwrap()}

#[test]
fn durable_pending_then_contiguous_replay_across_runtime_restart(){
    let dir=tempdir().unwrap();
    let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();
    let h=rt.handle();let scope=h.init_history().unwrap().wait().unwrap();
    assert_eq!(h.init_history().unwrap().wait().unwrap(),scope);
    let late=bytes(pos(scope,id(10,2),90));
    assert_eq!(h.history_store(scope,vec![late.clone()]).unwrap().wait().unwrap(),JournalReceipt{inserted:1,duplicates:0});
    assert!(h.history_replay(scope).unwrap().wait().unwrap().frontier.is_empty());
    rt.shutdown().unwrap();
    let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();
    let h=rt.handle();assert_eq!(h.init_history().unwrap().wait().unwrap(),scope);
    assert_eq!(h.history_records(scope).unwrap().wait().unwrap(),vec![late.clone()]);
    assert_eq!(h.history_store(scope,vec![bytes(start(scope,id(10,1))),late]).unwrap().wait().unwrap(),JournalReceipt{inserted:1,duplicates:1});
    let state=h.history_replay(scope).unwrap().wait().unwrap();
    assert_eq!(state.frontier[&u(10)],2);assert!(state.pending.is_empty());
    rt.shutdown().unwrap();
}

#[test]
fn conflicting_key_and_bad_record_roll_back_entire_batch(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();
    let scope=lib.init_history().unwrap();
    let first=bytes(start(scope,id(10,1)));lib.history_store(scope,std::slice::from_ref(&first)).unwrap();
    let mut altered=start(scope,id(10,1));
    if let Event::RunStarted{run,..}=&mut altered.event{*run=u(99);}
    let extra=bytes(start(scope,id(20,1)));
    assert!(lib.history_store(scope,&[extra.clone(),bytes(altered)]).is_err());
    assert!(lib.history_store(scope,&[extra,vec![0]]).is_err());
    assert_eq!(lib.history_records(scope).unwrap(),vec![first]);
    assert!(lib.history_store(scope,&[]).is_err());
    assert!(lib.history_store(scope,&vec![vec![1];MAX_JOURNAL_BATCH+1]).is_err());
}

#[test]
fn semantic_rejection_is_retained_but_not_acknowledged(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();
    let scope=lib.init_history().unwrap();
    lib.history_store(scope,&[bytes(start(scope,id(10,1))),bytes(pos(scope,id(10,2),101)),bytes(pos(scope,id(10,3),90))]).unwrap();
    let state=lib.history_replay(scope).unwrap();
    assert_eq!(state.frontier[&u(10)],1);
    assert_eq!(state.rejected[&id(10,2)],Rejection::OffsetOutsideSpace);
    assert!(state.pending.contains_key(&id(10,3)));
    assert_eq!(lib.history_records(scope).unwrap().len(),3);
}

#[test]
fn isolated_restore_preserves_bytes_archives_old_scope_and_does_not_reuse_identity(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let snap=dir.path().join("snap");let restored=dir.path().join("restored");
    let mut lib=Library::open(&root).unwrap();let old=lib.init_history().unwrap();
    let record=bytes(start(old,id(10,1)));lib.history_store(old,std::slice::from_ref(&record)).unwrap();
    let expected=lib.history_replay(old).unwrap();
    lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    Library::restore_backup(&snap,&restored).unwrap();
    let mut copy=Library::open(restored).unwrap();
    assert_eq!(copy.history_scopes().unwrap(),vec![JournalScope{scope:old,active:false}]);
    assert_eq!(copy.history_records(old).unwrap(),vec![record.clone()]);
    assert_eq!(copy.history_replay(old).unwrap(),expected);
    assert!(copy.history_store(old,std::slice::from_ref(&record)).is_err());
    let new=copy.init_history().unwrap();
    assert_ne!(new.library,old.library);assert_ne!(new.epoch,old.epoch);
    assert!(copy.history_records(new).unwrap().is_empty());
    assert!(copy.history_store(new,&[record]).is_err());
    assert_eq!(lib.history_scopes().unwrap(),vec![JournalScope{scope:old,active:true}]);
}

#[test]
fn actual_sqlite_insert_rejection_is_atomic_and_retryable(){
    let dir=tempdir().unwrap();let root=dir.path();
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_second BEFORE INSERT ON history_operation WHEN NEW.seq=2
        BEGIN SELECT RAISE(ABORT,'injected journal refusal'); END;").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    let batch=[bytes(start(scope,id(10,1))),bytes(pos(scope,id(10,2),90))];
    assert!(lib.history_store(scope,&batch).is_err());
    assert!(lib.history_records(scope).unwrap().is_empty());drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();db.execute_batch("DROP TRIGGER reject_second").unwrap();drop(db);
    let mut lib=Library::open(root).unwrap();
    assert_eq!(lib.history_store(scope,&batch).unwrap().inserted,2);
    assert_eq!(lib.history_replay(scope).unwrap().frontier[&u(10)],2);
}

#[test]
fn corrupted_record_blocks_replay_and_snapshot_completion(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let snap=dir.path().join("snap");
    let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
    lib.history_store(scope,&[bytes(start(scope,id(10,1)))]).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32)",[]).unwrap();drop(db);
    let lib=Library::open(root).unwrap();
    assert!(lib.history_replay(scope).is_err());
    assert!(lib.backup(&snap).is_err());
    assert!(!snap.join("manifest.tsv").exists());
    assert!(Library::verify_backup(snap).is_err());
}

#[test]
fn upgrade_v5_retains_book_and_checkpoint_and_creates_empty_journal(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    fs::write(&source,"hello").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
    let saved=lib.save_checkpoint(&book.edition_id,3,0).unwrap();let identity=lib.identity().unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DROP TABLE history_producer; DROP TABLE history_freeze; DROP TABLE history_draft; DROP TABLE history_local_request; DROP TABLE history_operation; DROP TABLE history_scope;
        DELETE FROM migration WHERE version>=6; PRAGMA user_version=5; COMMIT;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();
    assert_eq!(lib.identity().unwrap(),identity);assert_eq!(lib.resume(&book.edition_id).unwrap(),saved);
    assert!(lib.history_scopes().unwrap().is_empty());
    let scope=lib.init_history().unwrap();assert!(lib.history_records(scope).unwrap().is_empty());
    let snap=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(Library::verify_backup(&snap).unwrap().books,1);
    let old=Connection::open_with_flags(snap.join("library.db"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(old.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),5);
}
