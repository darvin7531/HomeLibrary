use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use rusqlite::Connection;
use std::{collections::{BTreeMap,BTreeSet},fs,path::PathBuf,process::{Command,Stdio},thread,time::{Duration,Instant}};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn entity(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn seed(s:&str)->Fields{BTreeMap::from([(Field::Title,Value::Text(s.into()))])}
fn create(scope:Scope,key:OpId,e:EntityId,title:&str)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:key,event:CatalogEvent::Create{entity:e,parent:None,fields:seed(title)}},
        delivery:BTreeMap::new()})
}
fn start(scope:Scope,key:OpId)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::RunStarted{
        profile:u(100),run:u(101),kind:RunKind::Initial,
        space:TextSpace{edition:u(102),resource_hash:[7;32],byte_len:100}}}
}
fn pos(scope:Scope,key:OpId,run_start:OpId,offset:u64)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::PositionRecorded{
        run_start,session:u(103),byte_offset:offset,kind:PositionKind::Active,supersedes:None}}
}
fn bytes(op:&MixedOperation)->Vec<u8>{encode_mixed(op).unwrap()}
fn local()->LocalCatalogCommand{LocalCatalogCommand::Create{entity:entity(60),parent:None,fields:seed("local")}}

#[test]
fn out_of_order_mixed_batches_survive_restart_and_archive_restore(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();
    let a=create(scope,id(10,1),entity(50),&"x".repeat(4096));
    let b=start(scope,id(10,2));let c=pos(scope,id(10,3),b.id,50);
    let r=bytes(&a);let late=encode_operation(&c).unwrap();
    assert!(r.len()>MAX_OPERATION_BYTES);
    assert_eq!(h.mixed_store(scope,vec![late.clone()]).unwrap().wait().unwrap(),JournalReceipt{inserted:1,duplicates:0});
    assert!(h.mixed_replay(scope).unwrap().wait().unwrap().frontier().is_empty());rt.shutdown().unwrap();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    assert_eq!(h.mixed_store(scope,vec![r.clone(),encode_operation(&b).unwrap(),late.clone(),r.clone()]).unwrap().wait().unwrap(),
        JournalReceipt{inserted:2,duplicates:2});
    let state=h.mixed_replay(scope).unwrap().wait().unwrap();assert!(state.is_complete());
    assert_eq!(state.frontier()[&u(10)],3);assert_eq!(state.history(b.id).unwrap().recommendation,
        Recommendation::Auto{candidate:c.id,byte_offset:50,reason:ResumeReason::SingleActive});
    let records=h.mixed_records(scope).unwrap().wait().unwrap();
    assert_eq!(records,vec![r,encode_operation(&b).unwrap(),late]);
    let snap=dir.path().join("snap");h.backup(&snap).unwrap().wait().unwrap();rt.shutdown().unwrap();
    Library::verify_backup(&snap).unwrap();let target=dir.path().join("restore");
    Library::restore_backup(&snap,&target).unwrap();let mut copy=Library::open(target).unwrap();
    assert_eq!(copy.mixed_records(scope).unwrap(),records);assert_eq!(copy.mixed_replay(scope).unwrap(),state);
    assert!(copy.mixed_store(scope,&records).is_err());
    let new=copy.init_history().unwrap();assert!(copy.mixed_store(new,&records).is_err());
    assert_eq!(copy.catalog_append(new,u(1),&local()).unwrap().fact.id.seq,1);
}

#[test]
fn duplicate_and_conflicting_ids_are_atomic_across_domains_and_batches(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=bytes(&create(scope,id(10,1),entity(50),"first"));
    let b=bytes(&create(scope,id(20,1),entity(51),"second"));
    let conflicting=encode_operation(&start(scope,id(10,1))).unwrap();
    assert!(lib.mixed_store(scope,&[a.clone(),b.clone(),conflicting.clone()]).is_err());
    assert!(lib.mixed_records(scope).unwrap().is_empty());
    assert_eq!(lib.mixed_store(scope,&[a.clone(),a.clone()]).unwrap(),JournalReceipt{inserted:1,duplicates:1});
    assert!(lib.mixed_store(scope,&[b.clone(),conflicting]).is_err());
    assert!(lib.mixed_store(scope,&[b.clone(),vec![0]]).is_err());
    assert!(lib.history_store(scope,std::slice::from_ref(&a)).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),vec![a]);
    assert_eq!(lib.mixed_store(scope,&[b]).unwrap().inserted,1);
}

#[test]
fn local_origin_is_denied_even_for_exact_retry_and_scope_is_checked(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let op=lib.catalog_append(scope,u(1),&local()).unwrap();
    let record=bytes(&MixedOperation::Catalog(op.clone()));
    let foreign=bytes(&create(Scope{epoch:u(99),..scope},id(20,1),entity(51),"foreign"));
    let remote=bytes(&create(scope,id(20,1),entity(51),"remote"));
    let future=bytes(&create(scope,OpId{seq:2,..op.fact.id},entity(52),"forged"));
    for invalid in [record.clone(),foreign,future]{
        assert!(lib.mixed_store(scope,&[remote.clone(),invalid]).is_err());
        assert_eq!(lib.mixed_records(scope).unwrap(),vec![record.clone()]);
    }
    assert_eq!(lib.catalog_append(scope,u(1),&local()).unwrap(),op);
    assert_eq!(lib.mixed_store(scope,&[remote]).unwrap().inserted,1);
}

#[test]
fn semantic_rejection_is_durable_evidence_not_accepted_frontier(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=create(scope,id(10,1),entity(50),"book");
    let b=pos(scope,id(10,2),a.id(),20); // wrong semantic domain
    let c=create(scope,id(10,3),entity(51),"next");
    let records=vec![bytes(&a),encode_operation(&b).unwrap(),bytes(&c)];
    assert_eq!(lib.mixed_store(scope,&records).unwrap().inserted,3);
    let state=lib.mixed_replay(scope).unwrap();
    assert_eq!(state.frontier()[&u(10)],1);
    assert_eq!(state.rejected()[&b.id],MixedRejection::CrossDomainReference);
    assert!(state.pending().contains_key(&c.id()));assert!(state.catalog().is_none());
    assert!(lib.catalog_append(scope,u(1),&local()).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),records);
}

#[test]
fn competing_entity_create_retains_both_facts_without_arrival_winner(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let a=bytes(&create(scope,id(10,1),entity(50),"a"));
    let b=bytes(&create(scope,id(20,1),entity(50),"b"));
    assert_eq!(lib.mixed_store(scope,&[b.clone(),a.clone()]).unwrap().inserted,2);
    let state=lib.mixed_replay(scope).unwrap();
    assert!(state.collision_report().is_some()&&state.catalog().is_none());
    assert!(lib.catalog_append(scope,u(1),&local()).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),vec![a,b]);
}

#[test]
fn mixed_insert_failure_rolls_back_whole_batch(){
    let dir=tempdir().unwrap();let root=dir.path();let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_second BEFORE INSERT ON history_operation WHEN NEW.seq=2
        BEGIN SELECT RAISE(ABORT,'mixed refusal'); END;").unwrap();
    let a=bytes(&create(scope,id(10,1),entity(50),"book"));
    let b=encode_operation(&start(scope,id(10,2))).unwrap();
    assert!(lib.mixed_store(scope,&[a.clone(),b.clone()]).is_err());assert!(lib.mixed_records(scope).unwrap().is_empty());
    db.execute_batch("DROP TRIGGER reject_second").unwrap();drop(db);
    assert_eq!(lib.mixed_store(scope,&[a,b]).unwrap().inserted,2);
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
}

#[test]
fn mixed_batch_limits_apply_before_queue_and_before_insert(){
    let dir=tempdir().unwrap();let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();
    let mut fields=BTreeMap::new();
    for field in [Field::Title,Field::Author,Field::Series,Field::Volume,Field::Description]{
        fields.insert(field,FieldPatch{value:Some(Value::Text("x".repeat(4096))),
            observed:(100..164).map(|n|id(n,1)).collect::<BTreeSet<_>>()});
    }
    let op=MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:id(10,2),event:CatalogEvent::Patch{entity:entity(50),generation:id(10,1),fields}},
        delivery:BTreeMap::new()});
    let record=bytes(&op);let count=MAX_MIXED_BATCH_BYTES/record.len()+1;
    assert!(count<=MAX_JOURNAL_BATCH);
    let invalid=vec![record.clone();count];
    assert!(h.mixed_store(scope,invalid.clone()).is_err());
    assert!(h.mixed_store(scope,vec![record.clone();MAX_JOURNAL_BATCH+1]).is_err());
    assert!(h.mixed_store(scope,vec![vec![0;MAX_MIXED_RECORD_BYTES+1]]).is_err());
    assert!(h.mixed_store(scope,vec![]).is_err());
    assert!(h.mixed_records(scope).unwrap().wait().unwrap().is_empty());rt.shutdown().unwrap();
    let mut lib=Library::open(dir.path()).unwrap();assert!(lib.mixed_store(scope,&invalid).is_err());
    let good=vec![record;count-1];
    assert_eq!(lib.mixed_store(scope,&good).unwrap(),JournalReceipt{inserted:1,duplicates:count-2});
}

#[test]
fn exact_record_capacity_allows_duplicates_and_rolls_back_overflow(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let count=MAX_JOURNAL_RECORDS-1;
    // Exercise the root record budget independently of the catalog fact
    // budget. The mixed scope contains one creation and a contiguous
    // history lineage, even in the expanded capacity profile.
    let record=|seq:u64|{
        match seq{
            1=>bytes(&create(scope,id(10,1),entity(1001),"x")),
            2=>encode_operation(&start(scope,id(10,2))).unwrap(),
            _=>{
                let mut op=pos(scope,id(10,seq),id(10,2),50);
                if let Event::PositionRecorded{ref mut supersedes,..}=op.event{
                    *supersedes=(seq>3).then(||id(10,seq-1));
                }
                encode_operation(&op).unwrap()
            }
        }
    };
    let records=(1..=count as u64).map(record).collect::<Vec<_>>();
    for batch in records.chunks(MAX_JOURNAL_BATCH){lib.mixed_store(scope,batch).unwrap();}
    let a=record(count as u64+1);
    let b=record(count as u64+2);
    assert!(lib.mixed_store(scope,&[a.clone(),b.clone()]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),count);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&a)).unwrap().inserted,1);
    assert_eq!(lib.mixed_store(scope,&[a]).unwrap().duplicates,1);
    assert!(lib.mixed_store(scope,&[b]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),MAX_JOURNAL_RECORDS);
}

#[test]
fn catalog_crash_child(){
    let Some(root)=std::env::var_os("HOMELIBRARY_CATALOG_CRASH")else{return};
    let root=PathBuf::from(root);let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let scope=h.init_history().unwrap().wait().unwrap();
    let op=h.catalog_append(scope,u(1),local()).unwrap().wait().unwrap();assert_eq!(op.fact.id.seq,1);
    fs::write(root.join("catalog-ready"),bytes(&MixedOperation::Catalog(op))).unwrap();
    loop{thread::park();}
}
#[test]
fn acknowledged_catalog_intent_survives_abrupt_process_kill(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");fs::create_dir(&root).unwrap();
    let mut child=Command::new(std::env::current_exe().unwrap()).args(["--exact","catalog_crash_child"])
        .env("HOMELIBRARY_CATALOG_CRASH",&root).stdout(Stdio::null()).spawn().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !root.join("catalog-ready").exists(){
        if child.try_wait().unwrap().is_some(){panic!("catalog child exited before receipt");}
        if Instant::now()>=deadline{let _=child.kill();let _=child.wait();panic!("catalog child timeout");}
        thread::sleep(Duration::from_millis(10));
    }
    // Marker creation follows committed command; do not rely on marker bytes
    // being fully written before killing the child.
    child.kill().unwrap();assert!(!child.wait().unwrap().success());
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    let records=lib.mixed_records(scope).unwrap();assert_eq!(records.len(),1);
    let first=lib.catalog_append(scope,u(1),&local()).unwrap();
    assert_eq!(records[0],bytes(&MixedOperation::Catalog(first)));
    assert_eq!(lib.catalog_append(scope,u(2),&LocalCatalogCommand::Create{entity:entity(61),parent:None,fields:seed("next")}).unwrap().fact.id.seq,2);
}

#[test]
fn catalog_fact_limit_is_independent_of_root_record_limit(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let count=MAX_CATALOG_FACTS-1;
    let record=|seq:u64|bytes(&create(scope,id(10,seq),entity(1000+seq as u128),"x"));
    let records=(1..=count as u64).map(record).collect::<Vec<_>>();
    for batch in records.chunks(MAX_JOURNAL_BATCH){lib.mixed_store(scope,batch).unwrap();}
    let a=record(count as u64+1);let b=record(count as u64+2);
    assert!(lib.mixed_store(scope,&[a.clone(),b.clone()]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),records);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&a)).unwrap().inserted,1);
    assert_eq!(lib.mixed_store(scope,&[a]).unwrap().duplicates,1);
    assert!(lib.mixed_store(scope,&[b]).is_err());
    let state=lib.mixed_replay(scope).unwrap();
    assert!(state.is_complete());assert_eq!(state.accepted().len(),MAX_CATALOG_FACTS);
    assert_eq!(state.catalog().unwrap().entities.len(),MAX_CATALOG_FACTS);
    #[cfg(feature="long-lived-journal")]
    {
        let run=start(scope,id(10,MAX_CATALOG_FACTS as u64+1));
        assert_eq!(lib.mixed_store(scope,&[encode_operation(&run).unwrap()]).unwrap().inserted,1);
        assert!(lib.mixed_replay(scope).unwrap().is_complete());
        assert_eq!(lib.retention_inventory().unwrap().records.used,MAX_CATALOG_FACTS+1);
    }
}
