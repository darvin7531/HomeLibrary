use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*,catalog::*,mixed_journal::*};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs,path::Path};
use tempfile::tempdir;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(origin:Uuid,seq:u64)->OpId{OpId{origin,seq}}
fn cat(scope:Scope,id:OpId)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id,event:CatalogEvent::Create{
            entity:EntityId{kind:EntityKind::Work,id:u(1000+id.seq as u128)},
            parent:None,fields:BTreeMap::from([(Field::Title,Value::Text("x".repeat(4096)))])}},
        delivery:BTreeMap::new()})
}
// Fixtures simulate a future writer. Direct SQL is not a supported API.
fn insert_fixture(root:&Path,op:&MixedOperation,request:Option<Uuid>)->Vec<u8>{
    let db=Connection::open(root.join("library.db")).unwrap();
    db.pragma_update(None,"foreign_keys","ON").unwrap();
    let scope=op.scope();let id=op.id();let record=encode_mixed(op).unwrap();let digest=Sha256::digest(&record);
    db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,?4,?5,?6)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),id.origin.as_bytes().as_slice(),id.seq as i64,&record,digest.as_slice()]).unwrap();
    if let Some(req)=request{
        db.execute("INSERT INTO history_local_request VALUES (?1,?2,?3,?4,?5)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),req.as_bytes().as_slice(),id.origin.as_bytes().as_slice(),id.seq as i64]).unwrap();
    }
    record
}
fn start(scope:Scope,id:OpId,profile:Uuid,edition:Uuid)->Operation{
    Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::RunStarted{
        profile,run:u(500),kind:RunKind::Initial,space:TextSpace{edition,resource_hash:Sha256::digest(b"abcdefghij").into(),byte_len:10}}}
}
fn pos(scope:Scope,id:OpId,run_start:OpId)->Operation{
    Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::PositionRecorded{
        run_start,session:u(501),byte_offset:4,kind:PositionKind::Active,supersedes:None}}
}
#[test]
fn legacy_read_apis_refuse_mixed_scope_and_runtime_returns_full_evidence(){
    let dir=tempdir().unwrap();let root=dir.path();
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    let a=cat(scope,key(u(20),1));let bytes=encode_mixed(&a).unwrap();
    assert!(lib.history_store(scope,std::slice::from_ref(&bytes)).is_err());
    lib.mixed_store(scope,std::slice::from_ref(&bytes)).unwrap();
    let h=start(scope,key(u(20),2),u(30),u(31));
    let p=pos(scope,key(u(20),3),h.id);
    lib.history_store(scope,&[encode_operation(&p).unwrap(),encode_operation(&h).unwrap()]).unwrap();
    assert!(lib.history_records(scope).is_err());assert!(lib.history_replay(scope).is_err());
    let records=lib.mixed_records(scope).unwrap();assert_eq!(records.len(),3);assert_eq!(records[0],bytes);
    let expected=lib.mixed_replay(scope).unwrap();
    assert!(expected.is_complete());assert_eq!(expected.frontier()[&u(20)],3);
    assert_eq!(expected.history(h.id).unwrap().recommendation,Recommendation::Auto{candidate:p.id,byte_offset:4,reason:ResumeReason::SingleActive});
    let other=start(scope,key(u(20),1),u(30),u(31));
    assert!(lib.history_store(scope,&[encode_operation(&other).unwrap()]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),records);drop(lib);
    let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();let handle=rt.handle();
    assert_eq!(handle.mixed_records(scope).unwrap().wait().unwrap(),records);
    assert_eq!(handle.mixed_replay(scope).unwrap().wait().unwrap(),expected);
    assert!(handle.history_replay(scope).unwrap().wait().is_err());rt.shutdown().unwrap();
}

#[test]
fn mixed_local_prefix_preserves_authoring_freeze_retry_choice_and_restore(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    fs::write(&source,b"abcdefghij").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
    let edition=Uuid::parse_str(&book.edition_id).unwrap();let identity=lib.identity().unwrap();
    let origin=Uuid::parse_str(&identity.origin_id).unwrap();let profile=Uuid::parse_str(&identity.profile_id).unwrap();
    let scope=lib.init_history().unwrap();
    let c=cat(scope,key(origin,1));
    let MixedOperation::Catalog(c)=c else{unreachable!()};
    let CatalogEvent::Create{entity,fields,..}=c.fact.event.clone() else{unreachable!()};
    let created=lib.catalog_append(scope,u(1),&LocalCatalogCommand::Create{entity,parent:None,fields}).unwrap();
    assert_eq!(created,c);
    let bytes=encode_mixed(&MixedOperation::Catalog(created)).unwrap();
    let cmd=LocalHistoryCommand::Record(start(scope,key(origin,2),profile,edition).event);
    assert!(lib.history_append(scope,u(1),&cmd).is_err());
    let run=lib.history_append(scope,u(2),&cmd).unwrap();assert_eq!(run.id.seq,2);
    let claim=ProducerClaim{scope,edition,run_start:run.id,session:u(501),expected_generation:0};
    let lease=lib.claim_history_producer(&claim).unwrap();
    let mut write=DraftWrite{scope,edition,run_start:run.id,session:lease.session,byte_offset:3,expected_revision:0};
    let draft=lib.save_fenced_checkpoint(&lease,&write).unwrap();
    let freeze=FreezeDraft{request:u(3),expected:draft,supersedes:None};
    let first=lib.freeze_fenced_draft(&lease,&freeze).unwrap();assert_eq!(first.id.seq,3);
    assert_eq!(lib.freeze_fenced_draft(&lease,&freeze).unwrap(),first);
    let expected=lib.mixed_replay(scope).unwrap().history(run.id).unwrap().choice_context;
    let choose=LocalHistoryCommand::Choose{expected,selected:first.id};
    let selected=lib.history_append(scope,u(4),&choose).unwrap();assert_eq!(selected.id.seq,4);
    assert_eq!(lib.history_append(scope,u(4),&choose).unwrap(),selected);
    write.expected_revision=1;write.byte_offset=6;
    let draft=lib.save_fenced_checkpoint(&lease,&write).unwrap();
    let snap=dir.path().join("snap");lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    let target=dir.path().join("restore");Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(target).unwrap();
    assert_eq!(copy.mixed_records(scope).unwrap(),lib.mixed_records(scope).unwrap());
    assert_eq!(copy.mixed_records(scope).unwrap()[0],bytes);
    assert_eq!(copy.history_draft(scope,edition).unwrap(),Some(draft.clone()));
    assert!(copy.history_producer(scope,edition).is_err());assert!(copy.history_append(scope,u(5),&cmd).is_err());
    assert_ne!(copy.init_history().unwrap(),scope);
    let next=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(5),expected:draft,supersedes:Some(first.id)}).unwrap();
    assert_eq!(next.id.seq,5);assert!(lib.mixed_replay(scope).unwrap().is_complete());
}

#[test]
fn incomplete_catalog_blocks_new_choice_but_does_not_invent_history_gaps(){
    let dir=tempdir().unwrap();let root=dir.path();let mut lib=Library::open(root).unwrap();
    let scope=lib.init_history().unwrap();let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let origin=Uuid::parse_str(&lib.identity().unwrap().origin_id).unwrap();
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(start(scope,key(origin,1),profile,u(31)).event)).unwrap();
    let p=lib.history_append(scope,u(2),&LocalHistoryCommand::Record(pos(scope,key(origin,2),run.id).event)).unwrap();
    let expected=lib.history_replay(scope).unwrap();let context=project_history(scope,expected.accepted.into_values(),run.id).unwrap().choice_context;
    let gap=cat(scope,key(u(60),2));lib.mixed_store(scope,&[encode_mixed(&gap).unwrap()]).unwrap();
    let state=lib.mixed_replay(scope).unwrap();
    assert!(state.catalog().is_none());assert_eq!(state.history(run.id).unwrap().recommendation,Recommendation::Incomplete);
    assert!(lib.history_append(scope,u(3),&LocalHistoryCommand::Choose{expected:context,selected:p.id}).is_err());
    let next=lib.history_append(scope,u(3),&LocalHistoryCommand::Record(pos(scope,key(origin,3),run.id).event)).unwrap();
    assert_eq!(next.id.seq,3);
}

#[test]
fn mixed_digest_scope_and_key_mismatch_fail_reads_and_backup(){
    for fault in 0..3{
        let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();
        let scope=lib.init_history().unwrap();let op=cat(scope,key(u(20),1));insert_fixture(&root,&op,None);
        let db=Connection::open(root.join("library.db")).unwrap();
        match fault{
            0=>{db.execute("UPDATE history_operation SET digest=zeroblob(32)",[]).unwrap();}
            1=>{db.execute("UPDATE history_operation SET seq=2",[]).unwrap();}
            _=>{
                let foreign=cat(Scope{epoch:u(99),..scope},op.id());
                let bytes=encode_mixed(&foreign).unwrap();let digest=Sha256::digest(&bytes);
                db.execute("UPDATE history_operation SET record=?1,digest=?2",params![bytes,digest.as_slice()]).unwrap();
            }
        }
        drop(db);
        assert!(lib.mixed_records(scope).is_err());assert!(lib.mixed_replay(scope).is_err());
        let snap=dir.path().join("snap");assert!(lib.backup(&snap).is_err());assert!(!snap.join("manifest.tsv").exists());
    }
}

#[test]
fn warm_draft_cache_rechecks_mixed_evidence_after_external_commit(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    fs::write(&source,b"abcdefghij").unwrap();let mut lib=Library::open(&root).unwrap();
    let book=lib.import_txt(&source).unwrap();let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();let scope=lib.init_history().unwrap();
    let remote=cat(scope,key(u(20),1));lib.mixed_store(scope,&[encode_mixed(&remote).unwrap()]).unwrap();
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(start(scope,key(u(90),1),profile,edition).event)).unwrap();
    let mut w=DraftWrite{scope,edition,run_start:run.id,session:u(501),byte_offset:2,expected_revision:0};
    let draft=lib.save_history_checkpoint(&w).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32) WHERE origin=?1",[u(20).as_bytes().as_slice()]).unwrap();drop(db);
    w.expected_revision=1;w.byte_offset=3;
    assert!(lib.save_history_checkpoint(&w).is_err());assert_eq!(lib.history_draft(scope,edition).unwrap(),Some(draft));
}

#[test]
fn history_only_public_replay_is_unchanged_and_mixed_read_agrees(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let h=start(scope,key(u(20),1),u(30),u(31));let p=pos(scope,key(u(20),2),h.id);
    lib.history_store(scope,&[encode_operation(&h).unwrap(),encode_operation(&p).unwrap()]).unwrap();
    assert_eq!(lib.mixed_records(scope).unwrap(),lib.history_records(scope).unwrap());
    let old=lib.history_replay(scope).unwrap();let mixed=lib.mixed_replay(scope).unwrap();
    assert_eq!(mixed.frontier(),&old.frontier);
    assert_eq!(mixed.history(h.id).unwrap(),project_history(scope,[h.clone(),p],h.id).unwrap());
}
