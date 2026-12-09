use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use rusqlite::Connection;
use std::{collections::BTreeMap,path::Path};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn edition(n:u128)->EntityId{EntityId{kind:EntityKind::Edition,id:u(n)}}
fn seed(title:&str)->Fields{BTreeMap::from([(Field::Title,Value::Text(title.into()))])}
fn create(scope:Scope,key:OpId,entity:EntityId,parent:Option<OpId>,title:&str)->Vec<u8>{
    encode_mixed(&MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:key,event:CatalogEvent::Create{entity,parent,fields:seed(title)}},
        delivery:BTreeMap::new()})).unwrap()
}
fn selection(source_creation:OpId,target:EntityId,request:u128,title:&str)->RecoverySelection{
    RecoverySelection{source_creation,target,request:u(request),fields:seed(title)}
}
fn fixture(root:&Path)->(Library,RecoveryPlan,Vec<Vec<u8>>){
    let live=root.join("live");let mut lib=Library::open(&live).unwrap();let source=lib.init_history().unwrap();
    let a=id(10,1);let b=id(20,1);let child=id(30,1);
    let records=vec![create(source,a,work(1),None,"first"),create(source,b,work(1),None,"rival"),
        create(source,child,edition(2),Some(b),"child")];
    lib.mixed_store(source,&records).unwrap();
    assert!(lib.mixed_replay(source).unwrap().collision_report().is_some());
    assert!(lib.recovery_preview(source).is_err());
    let snap=root.join("snap");lib.backup(&snap).unwrap();drop(lib);
    let restored=root.join("restored");Library::restore_backup(&snap,&restored).unwrap();
    let mut lib=Library::open(restored).unwrap();let target=lib.init_history().unwrap();
    let preview=lib.recovery_preview(source).unwrap();
    assert_eq!(preview.record_count,3);assert_eq!(preview.candidates.len(),3);
    assert_eq!(preview.candidates[2].parent_creation,Some(b));
    let plan=RecoveryPlan{source,evidence_digest:preview.evidence_digest,target,
        selections:vec![selection(a,work(100),1,"reviewed first"),selection(b,work(101),2,"reviewed rival"),
            selection(child,edition(102),3,"reviewed child")]};
    (lib,plan,records)
}
#[test]
fn explicit_recovery_maps_exact_parent_and_preserves_source_bytes(){
    let dir=tempdir().unwrap();let (mut lib,plan,records)=fixture(dir.path());
    let ops=lib.recover_catalog(&plan).unwrap();
    assert_eq!(ops.len(),3);
    assert_eq!(ops.iter().map(|o|o.fact.id.seq).collect::<Vec<_>>(),vec![1,2,3]);
    assert!(matches!(&ops[2].fact.event,CatalogEvent::Create{parent:Some(p),..} if *p==ops[1].fact.id));
    let state=lib.mixed_replay(plan.target).unwrap();assert!(state.is_complete());
    let entities=&state.catalog().unwrap().entities;
    assert_eq!(entities[&edition(102)].parent,Some(work(101)));
    assert_eq!(entities[&work(100)].generations[&ops[0].fact.id].fields[&Field::Title].alternatives.keys().next(),
        Some(&Some(Value::Text("reviewed first".into()))));
    assert_eq!(lib.mixed_records(plan.source).unwrap(),records);
    assert!(lib.mixed_replay(plan.source).unwrap().collision_report().is_some());
    assert_eq!(lib.recover_catalog(&plan).unwrap(),ops);
    drop(lib);
    let mut lib=Library::open(dir.path().join("restored")).unwrap();
    assert_eq!(lib.recover_catalog(&plan).unwrap(),ops);
    let next=lib.catalog_append(plan.target,u(4),&LocalCatalogCommand::Create{entity:work(103),parent:None,fields:seed("new")}).unwrap();
    assert_eq!(next.fact.id.seq,4);assert_eq!(lib.recover_catalog(&plan).unwrap(),ops);
    let snap=dir.path().join("new-snap");lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
}
#[test]
fn stale_and_ambiguous_plans_never_write(){
    let dir=tempdir().unwrap();let (mut lib,plan,records)=fixture(dir.path());
    for variant in 0..8{
        let mut bad=plan.clone();
        match variant{
            0=>bad.evidence_digest[0]^=1,
            1=>{bad.selections.remove(1);},
            2=>bad.selections.swap(1,2),
            3=>bad.selections[0].target=work(1),
            4=>bad.selections[0].target=edition(100),
            5=>bad.selections[1].target=bad.selections[0].target,
            6=>bad.selections[1].request=bad.selections[0].request,
            _=>bad.selections[1].source_creation=bad.selections[0].source_creation,
        }
        assert!(lib.recover_catalog(&bad).is_err(),"variant {variant}");
        assert!(lib.mixed_records(plan.target).unwrap().is_empty());
        assert_eq!(lib.mixed_records(plan.source).unwrap(),records);
    }
    assert_eq!(lib.recover_catalog(&plan).unwrap().len(),3);
}
#[test]
fn recovery_receipt_binds_entire_plan_and_cannot_be_reused_as_plain_create(){
    let dir=tempdir().unwrap();let (mut lib,plan,_)=fixture(dir.path());
    let ops=lib.recover_catalog(&plan).unwrap();
    let mut changed=plan.clone();changed.selections[2].fields=seed("changed");
    assert!(lib.recover_catalog(&changed).is_err());
    let mut changed=plan.clone();changed.selections.pop();
    assert!(lib.recover_catalog(&changed).is_err());
    let mut changed=plan.clone();changed.selections.iter_mut().for_each(|s|s.request=Uuid::new_v4());
    assert!(lib.recover_catalog(&changed).is_err());
    let plain=LocalCatalogCommand::Create{entity:work(100),parent:None,fields:seed("reviewed first")};
    assert!(lib.catalog_append(plan.target,u(1),&plain).is_err());
    assert_eq!(lib.recover_catalog(&plan).unwrap(),ops);
}
#[test]
fn injected_failure_rolls_back_all_recovered_entities_and_receipts(){
    let dir=tempdir().unwrap();let (mut lib,plan,records)=fixture(dir.path());
    let db=Connection::open(dir.path().join("restored/library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_second_recovery BEFORE INSERT ON history_operation WHEN NEW.seq=2
        BEGIN SELECT RAISE(ABORT,'recovery failure'); END;").unwrap();
    assert!(lib.recover_catalog(&plan).is_err());
    assert!(lib.mixed_records(plan.target).unwrap().is_empty());
    assert_eq!(db.query_row("SELECT count(*) FROM catalog_local_request",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(lib.mixed_records(plan.source).unwrap(),records);
    db.execute_batch("DROP TRIGGER reject_second_recovery").unwrap();drop(db);
    assert_eq!(lib.recover_catalog(&plan).unwrap().len(),3);
}
#[test]
fn runtime_preview_and_plan_limits(){
    let dir=tempdir().unwrap();let (lib,plan,_)=fixture(dir.path());drop(lib);
    let rt=Runtime::start(dir.path().join("restored"),RuntimeConfig::default()).unwrap();let h=rt.handle();
    let preview=h.recovery_preview(plan.source).unwrap().wait().unwrap();
    assert_eq!(preview.evidence_digest,plan.evidence_digest);
    let mut oversized=plan.clone();oversized.selections=vec![plan.selections[0].clone();MAX_RECOVERY_SELECTIONS+1];
    assert!(h.recover_catalog(oversized).is_err());
    let mut oversized=plan.clone();oversized.selections[0].fields=seed(&"x".repeat(MAX_METADATA_TEXT_BYTES+1));
    assert!(h.recover_catalog(oversized).is_err());
    assert_eq!(h.recover_catalog(plan.clone()).unwrap().wait().unwrap().len(),3);
    assert_eq!(h.recover_catalog(plan).unwrap().wait().unwrap().len(),3);
    rt.shutdown().unwrap();
}
