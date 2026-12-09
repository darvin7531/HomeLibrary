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

#[test]
fn incremental_index_handles_late_dependency_and_competing_creation(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=id(20,1);let patch=id(20,2);let child=id(30,1);let run=id(40,1);
    let late=id(10,1);let waiter=id(50,1);let independent=id(90,1);
    lib.mixed_store(scope,&[
        create(scope,a,work(1)),
        cat(scope,patch,CatalogEvent::Patch{entity:work(1),generation:a,
            fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text("edited".into())),observed:BTreeSet::from([a])})])},BTreeMap::new()),
        cat(scope,child,CatalogEvent::Create{entity:EntityId{kind:EntityKind::Edition,id:u(2)},parent:Some(a),fields:Fields::new()},BTreeMap::new()),
        history(scope,run,Event::RunStarted{profile:u(60),run:u(61),kind:RunKind::Initial,
            space:TextSpace{edition:u(2),resource_hash:[7;32],byte_len:100}},BTreeMap::from([(child.origin,1)])),
        cat(scope,waiter,CatalogEvent::Delete{entity:work(3),generation:late},BTreeMap::new()),
        create(scope,independent,work(4))
    ]).unwrap();
    let initial=lib.rebuild_journal_index(scope).unwrap();assert_eq!(initial.records,6);
    let mut shadow=lib.begin_shadow_replay(scope).unwrap();
    let before=lib.mixed_replay(scope).unwrap();assert!(before.pending().contains_key(&waiter));
    assert!(before.accepted().contains_key(&run));
    lib.mixed_store(scope,&[create(scope,late,work(3))]).unwrap();
    let next=lib.update_journal_index(scope).unwrap();assert_eq!(next.inserted,1);
    assert_eq!(next.affected,BTreeSet::from([late,waiter]));
    let audit=lib.refresh_shadow_replay(&mut shadow,&next).unwrap();assert_eq!(audit.affected,next.affected);
    assert_eq!(audit.newly_accepted,BTreeSet::from([late,waiter]));
    assert_eq!(next.report,lib.verify_journal_index(scope).unwrap());
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
    let rival=id(5,1);
    lib.mixed_store(scope,&[create(scope,rival,work(1))]).unwrap();
    let next=lib.update_journal_index(scope).unwrap();assert_eq!(next.inserted,1);
    assert_eq!(next.affected,BTreeSet::from([rival,a,patch,child,run]));
    let mut wrong=next.clone();wrong.report.source_digest[0]^=1;
    let old=shadow.state().clone();assert!(lib.refresh_shadow_replay(&mut shadow,&wrong).is_err());assert_eq!(shadow.state(),&old);
    let mut wrong=next.clone();wrong.affected.remove(&run);
    assert!(lib.refresh_shadow_replay(&mut shadow,&wrong).is_err());assert_eq!(shadow.state(),&old);
    let audit=lib.refresh_shadow_replay(&mut shadow,&next).unwrap();assert_eq!(audit.retracted,BTreeSet::from([a,patch,child,run]));
    let reference=lib.mixed_replay(scope).unwrap();
    assert_eq!(reference.collision_report().unwrap().blocked(),&next.affected);
    assert_eq!(shadow.state(),&reference);
    assert!(reference.accepted().contains_key(&independent));
    assert_eq!(next.report,lib.verify_journal_index(scope).unwrap());
    let no_op=lib.update_journal_index(scope).unwrap();
    assert_eq!(no_op.inserted,0);assert!(no_op.affected.is_empty());assert_eq!(no_op.report,next.report);
    let rebuilt=lib.rebuild_journal_index(scope).unwrap();
    // Different physical packing is allowed; canonical inventory is identical.
    assert_eq!(rebuilt.source_digest,next.report.source_digest);
    assert_eq!(rebuilt.required_edges,next.report.required_edges);
    assert_eq!(rebuilt.records,next.report.records);
    assert_eq!(lib.mixed_replay(scope).unwrap(),reference);
}
#[test]
fn incremental_index_refuses_schema_changes_and_missing_old_rows(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    lib.mixed_store(scope,&[create(scope,id(10,1),work(1))]).unwrap();
    lib.rebuild_journal_index(scope).unwrap();
    let db=Connection::open(dir.path().join(INDEX)).unwrap();
    db.execute("DROP INDEX edge_reverse",[]).unwrap();drop(db);
    assert!(lib.verify_journal_index(scope).is_err());assert!(lib.update_journal_index(scope).is_err());
    lib.rebuild_journal_index(scope).unwrap();
    let db=Connection::open(dir.path().join(INDEX)).unwrap();
    db.execute("DELETE FROM fact",[]).unwrap();drop(db);
    lib.mixed_store(scope,&[create(scope,id(10,2),work(2))]).unwrap();
    assert!(lib.update_journal_index(scope).is_err());
    // New inserts rolled back; the old manifest was not silently reset.
    let db=Connection::open(dir.path().join(INDEX)).unwrap();
    let n:i64=db.query_row("SELECT count(*) FROM fact",[],|r|r.get(0)).unwrap();
    assert_eq!(n,0);
    let n:i64=db.query_row("SELECT records FROM manifest",[],|r|r.get(0)).unwrap();assert_eq!(n,1);
    drop(db);assert_eq!(lib.mixed_records(scope).unwrap().len(),2);
    let rebuilt=lib.rebuild_journal_index(scope).unwrap();assert_eq!(rebuilt.records,2);
}
#[test]
fn incremental_index_rejects_source_deletion_and_changed_bytes_even_with_valid_digest(){
    use sha2::{Digest,Sha256};
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let record=create(scope,id(10,1),work(1));lib.mixed_store(scope,std::slice::from_ref(&record)).unwrap();
    let old=lib.rebuild_journal_index(scope).unwrap();
    let db=Connection::open(dir.path().join("library.db")).unwrap();
    let replacement=create(scope,id(10,1),work(2));
    db.execute("UPDATE history_operation SET record=?1,digest=?2",rusqlite::params![replacement,Sha256::digest(&replacement).as_slice()]).unwrap();
    assert!(lib.update_journal_index(scope).is_err());
    db.execute("DELETE FROM history_operation",[]).unwrap();
    assert!(lib.update_journal_index(scope).is_err());
    db.execute("INSERT INTO history_operation VALUES(?1,?2,?3,1,?4,?5)",
        rusqlite::params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
            u(10).as_bytes().as_slice(),&record,Sha256::digest(&record).as_slice()]).unwrap();
    drop(db);assert_eq!(lib.verify_journal_index(scope).unwrap(),old);
}
#[test]
fn incremental_update_respects_scope_and_runtime_disk_policy(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();h.rebuild_journal_index(scope).unwrap().wait().unwrap();
    h.mixed_store(scope,vec![create(scope,id(10,1),work(1))]).unwrap().wait().unwrap();
    let update=h.update_journal_index(scope).unwrap().wait().unwrap();assert_eq!(update.inserted,1);
    assert_eq!(h.verify_journal_index(scope).unwrap().wait().unwrap(),update.report);
    rt.shutdown().unwrap();
    let lib=Library::open_with_disk_policy(&root,DiskPolicy{min_free_bytes:0,max_payload_bytes:Some(1)}).unwrap();
    assert!(lib.update_journal_index(scope).is_err());assert_eq!(lib.verify_journal_index(scope).unwrap(),update.report);
    let snap=dir.path().join("snap");drop(lib);let lib=Library::open(&root).unwrap();lib.backup(&snap).unwrap();drop(lib);
    let restored=dir.path().join("restore");Library::restore_backup(&snap,&restored).unwrap();
    let mut copy=Library::open(&restored).unwrap();copy.rebuild_journal_index(scope).unwrap();
    let active=copy.init_history().unwrap();assert!(copy.update_journal_index(active).is_err());
    assert_eq!(copy.verify_journal_index(scope).unwrap().source_digest,update.report.source_digest);
}
