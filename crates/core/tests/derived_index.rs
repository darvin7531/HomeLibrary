use homelibrary_core::{Library,Runtime,RuntimeConfig,DiskPolicy,catalog::*,history::*,mixed_journal::*};
use rusqlite::Connection;
use std::collections::{BTreeMap,BTreeSet};
use tempfile::tempdir;
use uuid::Uuid;
const INDEX:&str=".journal-index.sqlite";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn cat(scope:Scope,id:OpId,event:CatalogEvent,delivery:BTreeMap<Uuid,u64>)->Vec<u8>{
    encode_mixed(&MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id,event},delivery})).unwrap()
}
fn create(scope:Scope,key:OpId,entity:EntityId)->Vec<u8>{
    cat(scope,key,CatalogEvent::Create{entity,parent:None,
        fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])},BTreeMap::new())
}
fn history(scope:Scope,id:OpId,event:Event,delivery:BTreeMap<Uuid,u64>)->Vec<u8>{
    encode_operation(&Operation{scope,id,schema:OP_SCHEMA,event,delivery}).unwrap()
}
#[test]
fn shadow_index_counts_distinct_edges_and_retains_all_evidence(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=id(10,1);let b=id(10,2);let missing=id(99,1);let run=id(20,1);
    let records=vec![
        create(scope,a,work(1)),
        cat(scope,b,CatalogEvent::Patch{entity:work(1),generation:a,
            fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,observed:BTreeSet::from([a,missing])})])},
            BTreeMap::from([(a.origin,1)])),
        create(scope,id(30,1),work(1)),
        history(scope,run,Event::RunStarted{profile:u(60),run:u(61),kind:RunKind::Initial,
            space:TextSpace{edition:u(62),resource_hash:[7;32],byte_len:100}},BTreeMap::new()),
        history(scope,id(20,2),Event::PositionRecorded{run_start:run,session:u(63),byte_offset:20,
            kind:PositionKind::Active,supersedes:None},BTreeMap::from([(run.origin,1)])),
    ];
    lib.mixed_store(scope,&records).unwrap();
    let state=lib.mixed_replay(scope).unwrap();assert!(!state.is_complete());assert!(state.collision_report().is_some());
    let report=lib.rebuild_journal_index(scope).unwrap();
    assert_eq!(report.records,5);assert_eq!(report.catalog_records,3);assert_eq!(report.catalog_edges,2);
    assert_eq!(report.required_edges,3);assert_eq!(report.value_bytes,8);
    assert_eq!(report.encoded_bytes,records.iter().map(Vec::len).sum::<usize>());assert!(report.fits_replay_budget);
    assert_eq!(report,lib.verify_journal_index(scope).unwrap());
    let db=Connection::open(dir.path().join(INDEX)).unwrap();
    let flags:i64=db.query_row("SELECT flags FROM edge WHERE origin=?1 AND seq=2 AND target_origin=?1",
        [a.origin.as_bytes().as_slice()],|r|r.get(0)).unwrap();assert_eq!(flags,3);
    let flags:i64=db.query_row("SELECT flags FROM edge WHERE target_origin=?1",[missing.origin.as_bytes().as_slice()],|r|r.get(0)).unwrap();assert_eq!(flags,1);
    let creations:i64=db.query_row("SELECT count(*) FROM fact WHERE entity_kind=1 AND entity_id=?1 AND tag=11",
        [work(1).id.as_bytes().as_slice()],|r|r.get(0)).unwrap();assert_eq!(creations,2);
    let run_rows:i64=db.query_row("SELECT count(*) FROM fact WHERE run_origin=?1 AND run_seq=1",
        [run.origin.as_bytes().as_slice()],|r|r.get(0)).unwrap();assert_eq!(run_rows,2);drop(db);
    assert_eq!(lib.mixed_replay(scope).unwrap(),state);
    drop(lib);let lib=Library::open(dir.path()).unwrap();assert_eq!(lib.verify_journal_index(scope).unwrap(),report);
}
#[test]
fn stale_and_corrupt_index_never_affect_reference_and_rebuild_repairs(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=create(scope,id(10,1),work(1));lib.mixed_store(scope,&[a]).unwrap();
    let report=lib.rebuild_journal_index(scope).unwrap();
    lib.mixed_store(scope,&[create(scope,id(10,2),work(2))]).unwrap();
    assert!(lib.verify_journal_index(scope).is_err());
    let new=lib.rebuild_journal_index(scope).unwrap();assert_ne!(report.source_digest,new.source_digest);
    let state=lib.mixed_replay(scope).unwrap();
    let db=Connection::open(dir.path().join(INDEX)).unwrap();
    db.execute("UPDATE edge SET flags=1",[]).unwrap();drop(db);
    assert!(lib.verify_journal_index(scope).is_err());
    assert_eq!(lib.mixed_replay(scope).unwrap(),state);
    assert_eq!(lib.rebuild_journal_index(scope).unwrap(),new);
    std::fs::write(dir.path().join(INDEX),b"broken").unwrap();
    assert!(lib.verify_journal_index(scope).is_err());
    assert_eq!(lib.rebuild_journal_index(scope).unwrap(),new);
    assert_eq!(lib.mixed_replay(scope).unwrap(),state);
}
#[test]
fn source_corruption_refuses_build_and_preserves_previous_index(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    lib.mixed_store(scope,&[create(scope,id(10,1),work(1))]).unwrap();
    let report=lib.rebuild_journal_index(scope).unwrap();let path=dir.path().join(INDEX);
    let before=std::fs::read(&path).unwrap();
    let db=Connection::open(dir.path().join("library.db")).unwrap();
    let digest:Vec<u8>=db.query_row("SELECT digest FROM history_operation",[],|r|r.get(0)).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32)",[]).unwrap();
    assert!(lib.verify_journal_index(scope).is_err());assert!(lib.rebuild_journal_index(scope).is_err());
    assert_eq!(std::fs::read(&path).unwrap(),before);
    db.execute("UPDATE history_operation SET digest=?1",[digest]).unwrap();drop(db);
    assert_eq!(lib.verify_journal_index(scope).unwrap(),report);
}
#[test]
fn backup_excludes_index_and_restore_rebuilds_archived_scope(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();
    let scope=lib.init_history().unwrap();lib.mixed_store(scope,&[create(scope,id(10,1),work(1))]).unwrap();
    let report=lib.rebuild_journal_index(scope).unwrap();let snap=dir.path().join("snap");
    lib.backup(&snap).unwrap();assert!(!snap.join(INDEX).exists());
    let restored=dir.path().join("restored");Library::restore_backup(&snap,&restored).unwrap();
    let mut copy=Library::open(&restored).unwrap();assert!(copy.verify_journal_index(scope).is_err());
    assert_eq!(copy.rebuild_journal_index(scope).unwrap(),report);
    let active=copy.init_history().unwrap();let empty=copy.rebuild_journal_index(active).unwrap();
    assert_eq!(empty.records,0);assert_eq!(empty.required_edges,0);assert!(empty.fits_replay_budget);
    assert!(copy.verify_journal_index(scope).is_err());assert_eq!(copy.verify_journal_index(active).unwrap(),empty);
    assert_eq!(copy.rebuild_journal_index(scope).unwrap(),report);
}
#[test]
fn runtime_shadow_index_is_explicit_and_disk_policy_is_enforced(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();h.mixed_store(scope,vec![create(scope,id(10,1),work(1))]).unwrap().wait().unwrap();
    assert!(h.verify_journal_index(scope).unwrap().wait().is_err());
    let report=h.rebuild_journal_index(scope).unwrap().wait().unwrap();
    assert_eq!(h.verify_journal_index(scope).unwrap().wait().unwrap(),report);rt.shutdown().unwrap();
    let lib=Library::open_with_disk_policy(&root,DiskPolicy{min_free_bytes:0,max_payload_bytes:Some(1)}).unwrap();
    assert!(lib.rebuild_journal_index(scope).is_err());
    assert_eq!(lib.verify_journal_index(scope).unwrap(),report);
}
