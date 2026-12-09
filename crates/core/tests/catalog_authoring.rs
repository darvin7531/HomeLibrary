use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(n:u128,seq:u64)->OpId{OpId{origin:u(n),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn edition(n:u128)->EntityId{EntityId{kind:EntityKind::Edition,id:u(n)}}
fn seed(title:&str)->Fields{BTreeMap::from([(Field::Title,Value::Text(title.into()))])}
fn create(entity:EntityId,title:&str)->LocalCatalogCommand{
    LocalCatalogCommand::Create{entity,parent:None,fields:seed(title)}
}
fn patch(entity:EntityId,generation:OpId,observed:OpId,title:&str)->LocalCatalogCommand{
    LocalCatalogCommand::Patch{target:EditTarget{entity,generation,parent_generation:None},
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text(title.into())),observed:BTreeSet::from([observed])})])}
}
fn start(profile:Uuid)->LocalHistoryCommand{
    LocalHistoryCommand::Record(Event::RunStarted{profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition:u(200),resource_hash:[7;32],byte_len:100}})
}
fn delete(lib:&Library,scope:Scope,entity:EntityId)->LocalCatalogCommand{
    let replay=lib.mixed_replay(scope).unwrap();let e=&replay.catalog().unwrap().entities[&entity];
    LocalCatalogCommand::Delete{target:EditTarget{entity,generation:e.visible_generation().unwrap(),parent_generation:None},
        expected:e.generation_context()}
}
fn restore(lib:&Library,scope:Scope,entity:EntityId,source:OpId)->LocalCatalogCommand{
    let replay=lib.mixed_replay(scope).unwrap();let e=&replay.catalog().unwrap().entities[&entity];
    LocalCatalogCommand::RestoreOrResolve{entity,parent_generation:None,expected:e.generation_context(),
        source,reviewed_versions:e.restoration_versions(source).unwrap(),fields:seed("restored")}
}
#[test]
fn command_digest_golden_and_bounded(){
    let scope=Scope{library:u(1),epoch:u(2)};
    let digest=catalog_command_digest(scope,&create(work(50),"abc")).unwrap();
    assert_eq!(digest.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""),
        "799fbf1f49af1268e975fd7b844d29226286bf1109390717ae2aeff7f4422e9d");
    assert_ne!(digest,catalog_command_digest(Scope{epoch:u(3),..scope},&create(work(50),"abc")).unwrap());
    assert_eq!(catalog_command_digest(scope,&create(work(50),&"x".repeat(4097))),Err(CatalogCommandDigestError::Capacity));
    let ids=(1..=4096).map(|n|key(n,1)).collect::<BTreeSet<_>>();
    let versions=BTreeMap::from([(Field::Title,ids.clone()),(Field::Author,ids.clone()),(Field::Description,ids)]);
    let reviewed_versions=(1..=2).map(|n|(key(n,1),versions.clone())).collect();
    let command=LocalCatalogCommand::RestoreOrResolve{entity:work(50),parent_generation:None,
        expected:GenerationContext{heads:BTreeSet::from([key(1,1)]),deletes:BTreeSet::new()},
        source:key(1,1),reviewed_versions,fields:seed("x")};
    assert_eq!(catalog_command_digest(scope,&command),Err(CatalogCommandDigestError::Capacity));
}
#[test]
fn interleaved_local_sequences_retry_after_restart_and_cross_domain_collision(){
    let dir=tempdir().unwrap();let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();let identity=h.identity().unwrap().wait().unwrap();
    let profile=Uuid::parse_str(&identity.profile_id).unwrap();let e=work(50);let create=create(e,"first");
    let a=h.catalog_append(scope,u(1),create.clone()).unwrap().wait().unwrap();
    let b=h.history_append(scope,u(2),start(profile)).unwrap().wait().unwrap();
    let edit=patch(e,a.fact.id,a.fact.id,"second");
    let c=h.catalog_append(scope,u(3),edit.clone()).unwrap().wait().unwrap();
    assert_eq!([a.fact.id.seq,b.id.seq,c.fact.id.seq],[1,2,3]);rt.shutdown().unwrap();
    let mut lib=Library::open(dir.path()).unwrap();
    assert_eq!(lib.catalog_append(scope,u(1),&create).unwrap(),a);
    assert_eq!(lib.catalog_append(scope,u(3),&edit).unwrap(),c);
    assert!(lib.catalog_append(scope,u(2),&create).is_err());
    assert!(lib.history_append(scope,u(1),&start(profile)).is_err());
    assert!(lib.catalog_append(scope,u(4),&edit).is_err());
    let d=lib.catalog_append(scope,u(4),&patch(e,a.fact.id,c.fact.id,"third")).unwrap();
    assert_eq!(d.fact.id.seq,4);
    let records=lib.mixed_records(scope).unwrap();assert_eq!(records.len(),4);
    assert_eq!(records[1],encode_operation(&b).unwrap());
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
}
#[test]
fn exact_parent_and_restore_review_are_bound_even_if_wire_event_would_match(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let e=work(50);let a=lib.catalog_append(scope,u(1),&create(e,"work")).unwrap();
    let child=LocalCatalogCommand::Create{entity:edition(51),
        parent:Some(ParentContext{work:e,generation:a.fact.id}),fields:seed("edition")};
    let c=lib.catalog_append(scope,u(2),&child).unwrap();
    let d=delete(&lib,scope,e);let removed=lib.catalog_append(scope,u(3),&d).unwrap();
    let r=restore(&lib,scope,e,a.fact.id);let restored=lib.catalog_append(scope,u(4),&r).unwrap();
    assert_eq!(lib.catalog_append(scope,u(3),&d).unwrap(),removed);
    assert_eq!(lib.catalog_append(scope,u(4),&r).unwrap(),restored);
    assert_eq!(lib.catalog_append(scope,u(2),&child).unwrap(),c);
    let mut changed=child.clone();
    if let LocalCatalogCommand::Create{parent:Some(p),..}=&mut changed{p.generation=restored.fact.id;}
    assert!(lib.catalog_append(scope,u(2),&changed).is_err());
    let mut changed=r.clone();
    if let LocalCatalogCommand::RestoreOrResolve{reviewed_versions,..}=&mut changed{reviewed_versions.clear();}
    assert!(lib.catalog_append(scope,u(4),&changed).is_err());
    let mut changed=d.clone();
    if let LocalCatalogCommand::Delete{expected,..}=&mut changed{expected.deletes.insert(removed.fact.id);}
    assert!(lib.catalog_append(scope,u(3),&changed).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),4);
}
#[test]
fn failed_intent_receipt_and_readback_are_atomic(){
    let dir=tempdir().unwrap();let root=dir.path();let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    let command=create(work(50),"book");
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_binding BEFORE INSERT ON catalog_local_request
        BEGIN SELECT RAISE(ABORT,'binding failure'); END;").unwrap();
    assert!(lib.catalog_append(scope,u(1),&command).is_err());assert!(lib.mixed_records(scope).unwrap().is_empty());
    assert_eq!(db.query_row("SELECT count(*) FROM history_local_request",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    db.execute_batch("DROP TRIGGER reject_binding; CREATE TRIGGER damage_binding AFTER INSERT ON catalog_local_request
        BEGIN UPDATE catalog_local_request SET binding_digest=zeroblob(32); END;").unwrap();
    assert!(lib.catalog_append(scope,u(1),&command).is_err());assert!(lib.mixed_records(scope).unwrap().is_empty());
    db.execute_batch("DROP TRIGGER damage_binding;").unwrap();drop(db);
    assert_eq!(lib.catalog_append(scope,u(1),&command).unwrap().fact.id.seq,1);
}
#[test]
fn incomplete_journal_blocks_new_catalog_intent_but_not_exact_retry(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let cmd=create(work(50),"book");let first=lib.catalog_append(scope,u(1),&cmd).unwrap();
    let LocalHistoryCommand::Record(event)=start(u(3)) else{unreachable!()};
    let pending=Operation{scope,id:key(80,2),schema:OP_SCHEMA,delivery:BTreeMap::new(),event};
    lib.history_store(scope,&[encode_operation(&pending).unwrap()]).unwrap();
    assert!(lib.catalog_append(scope,u(2),&create(work(51),"other")).is_err());
    assert_eq!(lib.catalog_append(scope,u(1),&cmd).unwrap(),first);
    assert_eq!(lib.mixed_records(scope).unwrap().len(),2);
}
#[test]
fn binding_corruption_blocks_retry_and_verified_snapshot(){
    for fault in 0..3{
        let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
        let cmd=create(work(50),"book");lib.catalog_append(scope,u(1),&cmd).unwrap();
        let db=Connection::open(root.join("library.db")).unwrap();
        let sql=match fault{
            0=>"UPDATE catalog_local_request SET command_digest=zeroblob(32)",
            1=>"UPDATE catalog_local_request SET binding_digest=zeroblob(32)",
            _=>"DELETE FROM catalog_local_request",
        };
        db.execute(sql,[]).unwrap();drop(db);
        assert!(lib.catalog_append(scope,u(1),&cmd).is_err());
        let snap=dir.path().join("snap");assert!(lib.backup(&snap).is_err());assert!(!snap.join("manifest.tsv").exists());
    }
}
#[test]
fn snapshot_preserves_catalog_intent_and_archives_authoring_scope(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();
    let scope=lib.init_history().unwrap();let cmd=create(work(50),"book");lib.catalog_append(scope,u(1),&cmd).unwrap();
    let snap=dir.path().join("snap");lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    let target=dir.path().join("restore");Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(&target).unwrap();
    assert_eq!(copy.mixed_records(scope).unwrap(),lib.mixed_records(scope).unwrap());
    assert!(copy.catalog_append(scope,u(1),&cmd).is_err());let new=copy.init_history().unwrap();
    assert_eq!(copy.catalog_append(new,u(1),&cmd).unwrap().fact.id.seq,1);
    copy.backup(dir.path().join("second")).unwrap();
}
#[test]
fn v11_upgrade_preserves_legacy_receipts_without_fabrication(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();
    let scope=lib.init_history().unwrap();let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let cmd=start(profile);let old=lib.history_append(scope,u(1),&cmd).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DELETE FROM migration WHERE version>=12; PRAGMA user_version=11; COMMIT;").unwrap();drop(db);
    let mut lib=Library::open(&root).unwrap();assert_eq!(lib.history_append(scope,u(1),&cmd).unwrap(),old);
    let a=lib.catalog_append(scope,u(2),&create(work(50),"book")).unwrap();assert_eq!(a.fact.id.seq,2);
    let snap=std::fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    Library::verify_backup(&snap).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),if cfg!(feature="long-lived-journal"){14}else{13});
    assert_eq!(db.query_row("SELECT count(*) FROM catalog_local_request",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}
#[test]
fn unsupported_v11_catalog_receipt_refuses_migration(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();
    let scope=lib.init_history().unwrap();let origin=Uuid::parse_str(&lib.identity().unwrap().origin_id).unwrap();drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DROP TABLE catalog_local_request; DELETE FROM migration WHERE version>=12; PRAGMA user_version=11; COMMIT;").unwrap();
    let op=MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:OpId{origin,seq:1},event:CatalogEvent::Create{entity:work(50),parent:None,fields:seed("x")}},
        delivery:BTreeMap::new()});
    let record=encode_mixed(&op).unwrap();let digest=Sha256::digest(&record);
    db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,1,?4,?5)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),origin.as_bytes().as_slice(),record,digest.as_slice()]).unwrap();
    db.execute("INSERT INTO history_local_request VALUES (?1,?2,?3,?4,1)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),u(1).as_bytes().as_slice(),origin.as_bytes().as_slice()]).unwrap();drop(db);
    assert!(Library::open(&root).is_err());
    let db=Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),11);
    assert_eq!(db.query_row("SELECT count(*) FROM history_operation",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}
