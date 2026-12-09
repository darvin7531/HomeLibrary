use homelibrary_core::{Library,catalog::*,history::*,mixed_journal::*};
use std::collections::{BTreeMap,BTreeSet};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn edition(n:u128)->EntityId{EntityId{kind:EntityKind::Edition,id:u(n)}}
fn seed(value:&str)->Fields{BTreeMap::from([(Field::Title,Value::Text(value.into()))])}
fn create(entity:EntityId,value:&str)->LocalCatalogCommand{
    LocalCatalogCommand::Create{entity,parent:None,fields:seed(value)}
}
fn patch(target:EditTarget,observed:&[OpId],value:Option<&str>)->LocalCatalogCommand{
    LocalCatalogCommand::Patch{target,fields:BTreeMap::from([(Field::Title,FieldPatch{
        value:value.map(|s|Value::Text(s.into())),observed:observed.iter().copied().collect()})])}
}
fn raw(scope:Scope,id:OpId,event:CatalogEvent)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id,event},delivery:BTreeMap::new()})
}
// Compare the production writer against the independent full catalog
// reference and full mixed prospective replay on every attempted command.
fn compare(lib:&mut Library,scope:Scope,request:Uuid,cmd:&LocalCatalogCommand)->Option<CatalogEnvelope>{
    let before=lib.mixed_records(scope).unwrap();let state=lib.mixed_replay(scope).unwrap();
    assert!(state.is_complete());
    let origin=Uuid::parse_str(&lib.identity().unwrap().origin_id).unwrap();
    let id=OpId{origin,seq:state.frontier().get(&origin).copied().unwrap_or(0)+1};
    let facts=state.accepted().values().filter_map(|op|match op{
        MixedOperation::Catalog(c)=>Some(c.fact.clone()),_=>None}).collect::<Vec<_>>();
    assert_eq!(state.catalog(),Some(&project_catalog(scope,facts.clone()).unwrap()));
    let reference=prepare_catalog_command(scope,&facts,id,cmd);
    let result=lib.catalog_append(scope,request,cmd);
    match reference{
        Ok(fact)=>{
            let expected=CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,fact,delivery:BTreeMap::new()};
            let next=replay_mixed(scope,state.accepted().values().cloned().chain([MixedOperation::Catalog(expected.clone())])).unwrap();
            assert!(next.is_complete());assert_eq!(result.unwrap(),expected);
            assert_eq!(lib.mixed_replay(scope).unwrap(),next);
            assert_eq!(lib.catalog_append(scope,request,cmd).unwrap(),expected);
            Some(expected)
        }
        Err(_)=>{
            assert!(result.is_err());assert_eq!(lib.mixed_records(scope).unwrap(),before);None
        }
    }
}
#[test]
fn durable_writer_matches_independent_reference_across_conflict_delete_restore_and_history(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let parent=work(50);let child=edition(51);
    let a=compare(&mut lib,scope,u(1),&create(parent,"old")).unwrap().fact.id;
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let run=lib.history_append(scope,u(2),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,space:TextSpace{edition:child.id,resource_hash:[7;32],byte_len:100}})).unwrap();
    let b=compare(&mut lib,scope,u(3),&LocalCatalogCommand::Create{entity:child,parent:Some(ParentContext{work:parent,generation:a}),fields:seed("edition")}).unwrap().fact.id;
    let target=EditTarget{entity:parent,generation:a,parent_generation:None};
    let local=compare(&mut lib,scope,u(4),&patch(target,&[a],Some("local"))).unwrap().fact.id;
    let remote=key(80,1);
    let rival=raw(scope,remote,CatalogEvent::Patch{entity:parent,generation:a,
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text("remote".into())),observed:BTreeSet::from([a])})])});
    lib.mixed_store(scope,&[encode_mixed(&rival).unwrap()]).unwrap();
    assert!(compare(&mut lib,scope,u(5),&patch(target,&[local],Some("stale"))).is_none());
    let resolved=compare(&mut lib,scope,u(5),&patch(target,&[local,remote],None)).unwrap().fact.id;
    let state=lib.mixed_replay(scope).unwrap();let e=&state.catalog().unwrap().entities[&parent];
    let delete=LocalCatalogCommand::Delete{target,expected:e.generation_context()};
    compare(&mut lib,scope,u(6),&delete).unwrap();
    assert!(compare(&mut lib,scope,u(7),&patch(EditTarget{entity:child,generation:b,parent_generation:Some(a)},&[b],Some("hidden"))).is_none());
    let state=lib.mixed_replay(scope).unwrap();let e=&state.catalog().unwrap().entities[&parent];
    let restore=LocalCatalogCommand::RestoreOrResolve{entity:parent,parent_generation:None,expected:e.generation_context(),
        source:a,reviewed_versions:e.restoration_versions(a).unwrap(),fields:seed("restored")};
    let mut stale=restore.clone();if let LocalCatalogCommand::RestoreOrResolve{reviewed_versions,..}=&mut stale{reviewed_versions.clear();}
    assert!(compare(&mut lib,scope,u(7),&stale).is_none());
    let restored=compare(&mut lib,scope,u(7),&restore).unwrap().fact.id;
    assert!(compare(&mut lib,scope,u(8),&patch(EditTarget{entity:child,generation:b,parent_generation:Some(a)},&[b],Some("stale parent"))).is_none());
    compare(&mut lib,scope,u(8),&patch(EditTarget{entity:child,generation:b,parent_generation:Some(restored)},&[b],Some("new child"))).unwrap();
    let invalid=LocalCatalogCommand::Patch{target:EditTarget{entity:parent,generation:restored,parent_generation:None},
        fields:BTreeMap::new()};
    assert!(compare(&mut lib,scope,u(9),&invalid).is_none());
    let state=lib.mixed_replay(scope).unwrap();assert!(state.accepted().contains_key(&run.id));
    assert!(state.accepted().contains_key(&resolved));let before=lib.mixed_records(scope).unwrap();
    drop(lib);let lib=Library::open(dir.path()).unwrap();
    assert_eq!(lib.mixed_records(scope).unwrap(),before);assert_eq!(lib.mixed_replay(scope).unwrap(),state);
}
#[test]
fn prospective_shared_budget_still_rejects_before_receipt_and_preserves_every_record(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    // A dense complete catalog exactly consumes the value budget. A valid
    // local intent alone is insufficient: prospective full replay must fail.
    let units=MAX_CATALOG_VALUE_BYTES/MAX_METADATA_TEXT_BYTES;
    let full=units/5;let tail=units%5;
    let mut batch=Vec::new();
    for n in 0..=full{
        let fields=[Field::Title,Field::Author,Field::Series,Field::Volume,Field::Description]
            .into_iter().take(if n==full{tail}else{5})
            .map(|f|(f,Value::Text("x".repeat(MAX_METADATA_TEXT_BYTES)))).collect();
        let op=raw(scope,key(80,n as u64+1),CatalogEvent::Create{entity:work(1000+n as u128),parent:None,fields});
        batch.push(encode_mixed(&op).unwrap());
        if batch.len()==32||n==full{lib.mixed_store(scope,&batch).unwrap();batch.clear();}
    }
    let before=lib.mixed_records(scope).unwrap();
    let state=lib.mixed_replay(scope).unwrap();assert!(state.is_complete());drop(state);
    assert!(lib.catalog_append(scope,u(1),&create(work(9000),"overflow")).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),before);
    let cmd=LocalCatalogCommand::Create{entity:work(9000),parent:None,fields:Fields::new()};
    assert_eq!(lib.catalog_append(scope,u(1),&cmd).unwrap().fact.id.seq,1);
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
}

#[test]
fn incomplete_history_append_reloads_all_evidence_and_unblocks_late_dependency(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let origin=Uuid::parse_str(&lib.identity().unwrap().origin_id).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let start=OpId{origin,seq:1};
    let late=Operation{scope,id:key(80,1),schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::PositionRecorded{run_start:start,session:u(55),byte_offset:20,kind:PositionKind::Active,supersedes:None}};
    let bad=raw(scope,key(90,1),CatalogEvent::Delete{entity:work(50),generation:start});
    let good=raw(scope,key(100,1),CatalogEvent::Create{entity:work(51),parent:None,fields:seed("independent")});
    let records=vec![encode_operation(&late).unwrap(),encode_mixed(&bad).unwrap(),encode_mixed(&good).unwrap()];
    lib.mixed_store(scope,&records).unwrap();
    let state=lib.mixed_replay(scope).unwrap();assert!(!state.is_complete());assert_eq!(state.pending().len(),2);
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(200),kind:RunKind::Initial,space:TextSpace{edition:u(201),resource_hash:[7;32],byte_len:100}})).unwrap();
    assert_eq!(run.id,start);
    let expected=replay_mixed(scope,[late.clone().into(),bad.clone(),good.clone(),run.clone().into()]).unwrap();
    let actual=lib.mixed_replay(scope).unwrap();assert_eq!(actual,expected);
    assert!(actual.accepted().contains_key(&late.id));assert_eq!(actual.rejected()[&bad.id()],MixedRejection::CrossDomainReference);
    assert_eq!(actual.history(start).unwrap().recommendation,Recommendation::Incomplete);
    let stored=lib.mixed_records(scope).unwrap();assert_eq!(stored.len(),4);
    for record in records{assert!(stored.contains(&record));}
    let second=lib.history_append(scope,u(2),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:start,session:u(56),byte_offset:30,kind:PositionKind::Active,supersedes:None})).unwrap();
    assert_eq!(second.id.seq,2);assert_eq!(lib.mixed_replay(scope).unwrap().rejected(),actual.rejected());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),5);
}
