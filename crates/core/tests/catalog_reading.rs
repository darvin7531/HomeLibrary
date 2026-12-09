use homelibrary_core::{Book,Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs,path::Path};
use tempfile::tempdir;
use uuid::Uuid;
const TEXT:&str="Hello, мир!";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn fixture(root:&Path)->(Library,Scope,Book,TextSpace,TxtCatalogLink){
    let source=root.join("book.txt");fs::write(&source,TEXT).unwrap();
    let mut lib=Library::open(root.join("live")).unwrap();
    let book=lib.import_txt(&source).unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:book.bytes as u64};
    let scope=lib.init_history().unwrap();
    let link=lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    (lib,scope,book,space,link)
}
fn hide(lib:&mut Library,scope:Scope,link:&TxtCatalogLink){
    let entity=EntityId{kind:EntityKind::Work,id:link.work};
    let state=lib.mixed_replay(scope).unwrap();
    let e=&state.catalog().unwrap().entities[&entity];
    lib.catalog_append(scope,u(99),&LocalCatalogCommand::Delete{
        target:EditTarget{entity,generation:link.work_creation,parent_generation:None},
        expected:e.generation_context()}).unwrap();
}
#[test]
fn explicit_run_and_verified_resume_without_legacy_offset_fallback(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,space,_)=fixture(dir.path());
    lib.save_checkpoint(&book.edition_id,9,0).unwrap();
    let run=lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).unwrap();
    assert_eq!(lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).unwrap(),run);
    assert_eq!(run.id.seq,3);
    let state=lib.catalog_reading_state(scope,space.edition,run.id).unwrap();
    assert_eq!(state.history.recommendation,Recommendation::NoPosition);
    assert!(state.draft.is_none()&&state.history.coverage.is_empty());
    let pos=lib.history_append(scope,u(4),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:run.id,session:u(11),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    let state=lib.catalog_reading_state(scope,space.edition,run.id).unwrap();
    assert_eq!(state.history.recommendation,Recommendation::Auto{candidate:pos.id,byte_offset:7,reason:ResumeReason::SingleActive});
    let reread=lib.start_catalog_run(scope,u(5),&space,u(101),RunKind::Reread).unwrap();
    assert_eq!(lib.catalog_reading_state(scope,space.edition,reread.id).unwrap().history.recommendation,Recommendation::NoPosition);
    assert_eq!(lib.resume(&book.edition_id).unwrap().byte_offset,9);
}
#[test]
fn draft_is_separate_and_hidden_catalog_preserves_existing_progress(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,space,link)=fixture(dir.path());
    let run=lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).unwrap();
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:run.id,session:u(10),expected_generation:0}).unwrap();
    let draft=lib.save_fenced_checkpoint(&lease,&DraftWrite{scope,edition:space.edition,run_start:run.id,session:u(10),byte_offset:7,expected_revision:0}).unwrap();
    let state=lib.catalog_reading_state(scope,space.edition,run.id).unwrap();
    assert_eq!(state.draft,Some(draft.clone()));assert_eq!(state.history.recommendation,Recommendation::Incomplete);
    assert!(state.history.coverage.is_empty());
    hide(&mut lib,scope,&link);
    assert!(lib.start_catalog_run(scope,u(4),&space,u(101),RunKind::Reread).is_err());
    assert!(lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).is_err());
    assert!(lib.catalog_reading_state(scope,space.edition,run.id).is_err());
    assert!(lib.read_catalog_txt(scope,space.edition).is_err());
    let cmd=LocalHistoryCommand::Record(run.event.clone());
    assert_eq!(lib.history_append(scope,u(3),&cmd).unwrap(),run);
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    assert!(lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(102),kind:RunKind::Reread,space:space.clone()})).is_err());
    // Preservation of already recorded local intent remains available.
    let published=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(6),expected:draft,supersedes:None}).unwrap();
    assert!(matches!(published.event,Event::PositionRecorded{byte_offset:7,..}));
    assert_eq!(lib.resume(&book.edition_id).unwrap().byte_offset,7);
    assert_eq!(lib.read_text(&book.edition_id).unwrap(),TEXT);
    lib.backup(dir.path().join("snap")).unwrap();
}
#[test]
fn invalid_coordinate_foreign_profile_and_utf8_candidate_fail_closed(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,space,_)=fixture(dir.path());
    let mut wrong=space.clone();wrong.resource_hash[0]^=1;
    assert!(lib.start_catalog_run(scope,u(3),&wrong,u(100),RunKind::Initial).is_err());
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    assert!(lib.history_append(scope,u(3),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,space:wrong})).is_err());
    let run=lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).unwrap();
    let foreign=Operation{scope,id:OpId{origin:u(55),seq:1},schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::RunStarted{profile:u(56),run:u(57),kind:RunKind::Initial,space:space.clone()}};
    lib.mixed_store(scope,&[encode_operation(&foreign).unwrap()]).unwrap();
    assert!(lib.catalog_reading_state(scope,space.edition,foreign.id).is_err());
    let bad=Operation{scope,id:OpId{origin:u(55),seq:2},schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::PositionRecorded{run_start:run.id,session:u(11),byte_offset:8,kind:PositionKind::Active,supersedes:None}};
    lib.mixed_store(scope,&[encode_operation(&bad).unwrap()]).unwrap();
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
    assert!(lib.catalog_reading_state(scope,space.edition,run.id).is_err());
}
#[test]
fn runtime_start_resume_and_corrupt_file(){
    let dir=tempdir().unwrap();let (lib,scope,book,space,_)=fixture(dir.path());drop(lib);
    let root=dir.path().join("live");let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    let run=h.start_catalog_run(scope,u(3),space.clone(),u(100),RunKind::Initial).unwrap().wait().unwrap();
    assert_eq!(h.read_catalog_txt(scope,space.edition).unwrap().wait().unwrap(),TEXT);
    assert_eq!(h.catalog_reading_state(scope,space.edition,run.id).unwrap().wait().unwrap().history.recommendation,Recommendation::NoPosition);
    fs::write(root.join("objects").join(&book.hash),vec![b'x';book.bytes as usize]).unwrap();
    assert!(h.read_catalog_txt(scope,space.edition).unwrap().wait().is_err());
    assert!(h.start_catalog_run(scope,u(4),space.clone(),u(101),RunKind::Reread).unwrap().wait().is_err());
    assert!(h.catalog_reading_state(scope,space.edition,run.id).unwrap().wait().is_err());
    assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap().len(),3);
    rt.shutdown().unwrap();
}

#[test]
fn normalized_coverage_cannot_hide_invalid_original_utf8_boundary(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,space,_)=fixture(dir.path());
    let run=lib.start_catalog_run(scope,u(3),&space,u(100),RunKind::Initial).unwrap();
    let a=lib.history_append(scope,u(4),&LocalHistoryCommand::Record(Event::TraversalRecorded{
        run_start:run.id,session:u(11),interval:Interval{start:0,end:8},supersedes:None})).unwrap();
    lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::TraversalRecorded{
        run_start:run.id,session:u(11),interval:Interval{start:8,end:9},supersedes:Some(a.id)})).unwrap();
    let state=lib.mixed_replay(scope).unwrap().history(run.id).unwrap();
    assert_eq!(state.coverage,vec![Interval{start:0,end:9}]);
    assert!(matches!(state.recommendation,Recommendation::Auto{byte_offset:9,..}));
    assert!(lib.catalog_reading_state(scope,space.edition,run.id).is_err());
}
