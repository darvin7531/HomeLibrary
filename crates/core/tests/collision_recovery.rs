use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn edition(n:u128)->EntityId{EntityId{kind:EntityKind::Edition,id:u(n)}}
fn seed(s:&str)->Fields{BTreeMap::from([(Field::Title,Value::Text(s.into()))])}
fn cat(scope:Scope,key:OpId,event:CatalogEvent)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:key,event},delivery:BTreeMap::new()})
}
fn create(scope:Scope,key:OpId,entity:EntityId,parent:Option<OpId>,title:&str)->MixedOperation{
    cat(scope,key,CatalogEvent::Create{entity,parent,fields:seed(title)})
}
fn start(scope:Scope,key:OpId,profile:Uuid,edition:Uuid)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::RunStarted{
        profile,run:u(500+key.seq as u128),kind:RunKind::Initial,
        space:TextSpace{edition,resource_hash:Sha256::digest(b"abcdefghij").into(),byte_len:10}}}
}
fn pos(scope:Scope,key:OpId,run_start:OpId)->Operation{
    Operation{scope,id:key,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:Event::PositionRecorded{
        run_start,session:u(501),byte_offset:4,kind:PositionKind::Active,supersedes:None}}
}
fn bytes(op:&MixedOperation)->Vec<u8>{encode_mixed(op).unwrap()}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn local_create(entity:EntityId,title:&str)->LocalCatalogCommand{
    LocalCatalogCommand::Create{entity,parent:None,fields:seed(title)}
}

#[test]
fn all_competing_roots_and_transitive_dependents_reported_without_arrival_winner(){
    let s=scope();let a=id(10,1);let b=id(20,1);let c=id(30,2);let child=id(40,1);
    let tail=id(10,2);let delivery=id(50,1);let patch=id(40,2);let good=id(60,1);
    let mut cross=start(s,delivery,u(100),u(101));cross.delivery.insert(tail.origin,tail.seq);
    let ops=vec![create(s,a,work(1),None,"a"),create(s,b,work(1),None,"b"),
        create(s,c,work(1),None,"pending c"),create(s,child,edition(2),Some(b),"child"),
        start(s,tail,u(100),u(101)).into(),cross.into(),
        cat(s,patch,CatalogEvent::Patch{entity:edition(2),generation:child,
            fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text("edited".into())),
                observed:BTreeSet::from([child])})])}),
        create(s,good,work(3),None,"independent")];
    let expected=replay_mixed(s,ops.iter().cloned()).unwrap();
    let report=expected.collision_report().unwrap();
    assert_eq!(report.creations()[&work(1)],BTreeSet::from([a,b,c]));
    assert_eq!(report.blocked(),&BTreeSet::from([a,b,c,child,tail,delivery,patch]));
    assert_eq!(expected.rejected()[&a],MixedRejection::CompetingCreation(work(1)));
    assert_eq!(expected.rejected()[&b],MixedRejection::CompetingCreation(work(1)));
    assert!(expected.pending().contains_key(&c));
    assert_eq!(expected.accepted().keys().copied().collect::<Vec<_>>(),vec![good]);
    assert_eq!(expected.frontier(),&BTreeMap::from([(good.origin,1)]));
    assert!(expected.catalog().is_none());
    assert_eq!(expected.diagnostic_catalog().entities.keys().copied().collect::<Vec<_>>(),vec![work(3)]);
    for offset in 0..ops.len(){
        let mut reordered=ops.clone();reordered.rotate_left(offset);
        if offset%2==0{reordered.reverse();}
        reordered.push(ops[0].clone());
        assert_eq!(replay_mixed(s,reordered).unwrap(),expected);
    }
}
#[test]
fn multiple_collision_groups_share_blocked_tail_and_keep_unrelated_history(){
    let s=scope();let a=id(10,1);let b=id(20,1);let c=id(30,1);let d=id(40,1);
    let mut shared=start(s,id(50,1),u(100),u(101));shared.delivery.extend([(a.origin,1),(c.origin,1)]);
    let run=start(s,id(60,1),u(100),u(102));let p=pos(s,id(60,2),run.id);
    let state=replay_mixed(s,[create(s,a,work(1),None,"a"),create(s,b,work(1),None,"b"),
        create(s,c,work(2),None,"c"),create(s,d,work(2),None,"d"),shared.into(),run.clone().into(),p.into()]).unwrap();
    let report=state.collision_report().unwrap();
    assert_eq!(report.creations().len(),2);assert_eq!(report.blocked().len(),5);
    assert_eq!(state.frontier(),&BTreeMap::from([(u(60),2)]));
    assert_eq!(state.history(run.id).unwrap().recommendation,Recommendation::Incomplete);
    assert!(state.catalog().is_none());
}

#[test]
fn runtime_replays_independent_prefix_and_blocks_catalog_authoring_after_collision(){
    let dir=tempdir().unwrap();let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
    let s=h.init_history().unwrap().wait().unwrap();let identity=h.identity().unwrap().wait().unwrap();
    let profile=Uuid::parse_str(&identity.profile_id).unwrap();
    let a=create(s,id(10,1),work(1),None,"a");let b=create(s,id(20,1),work(1),None,"b");
    let good=create(s,id(30,1),work(2),None,"independent");
    h.mixed_store(s,vec![bytes(&a),bytes(&b),bytes(&good)]).unwrap().wait().unwrap();
    let state=h.mixed_replay(s).unwrap().wait().unwrap();assert_eq!(state.diagnostic_catalog().entities.len(),1);
    let run=h.history_append(s,u(1),LocalHistoryCommand::Record(start(s,id(90,1),profile,u(100)).event)).unwrap().wait().unwrap();
    assert_eq!(run.id.seq,1);
    let p=h.history_append(s,u(2),LocalHistoryCommand::Record(pos(s,id(90,2),run.id).event)).unwrap().wait().unwrap();
    assert_eq!(p.id.seq,2);
    assert!(h.catalog_append(s,u(3),local_create(work(3),"blocked")).unwrap().wait().is_err());
    let state=h.mixed_replay(s).unwrap().wait().unwrap();assert!(state.accepted().contains_key(&p.id));
    assert_eq!(state.history(run.id).unwrap().recommendation,Recommendation::Incomplete);
    let before=h.mixed_records(s).unwrap().wait().unwrap();rt.shutdown().unwrap();
    let lib=Library::open(dir.path()).unwrap();assert_eq!(lib.mixed_records(s).unwrap(),before);
    assert_eq!(lib.mixed_replay(s).unwrap(),state);
}

#[test]
fn collision_retracts_cached_run_but_backup_and_isolated_restore_preserve_quarantined_draft(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    fs::write(&source,b"abcdefghij").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
    let edition=Uuid::parse_str(&book.edition_id).unwrap();let identity=lib.identity().unwrap();
    let profile=Uuid::parse_str(&identity.profile_id).unwrap();let s=lib.init_history().unwrap();
    let cmd=local_create(work(1),"local");let a=lib.catalog_append(s,u(1),&cmd).unwrap();
    let run=lib.history_append(s,u(2),&LocalHistoryCommand::Record(start(s,id(90,1),profile,edition).event)).unwrap();
    let lease=lib.claim_history_producer(&ProducerClaim{scope:s,edition,run_start:run.id,session:u(501),expected_generation:0}).unwrap();
    let mut write=DraftWrite{scope:s,edition,run_start:run.id,session:lease.session,byte_offset:2,expected_revision:0};
    let draft=lib.save_fenced_checkpoint(&lease,&write).unwrap();
    let healthy=dir.path().join("healthy");let report=lib.backup(&healthy).unwrap();
    assert_eq!((report.quarantined_drafts,report.quarantined_producers),(0,0));
    // Exact successful local retry is evidence, not proof of current admission.
    let rival=create(s,id(20,1),work(1),None,"remote");lib.mixed_store(s,&[bytes(&rival)]).unwrap();
    let state=lib.mixed_replay(s).unwrap();
    assert!(state.collision_report().unwrap().blocked().contains(&run.id));
    assert!(!state.accepted().contains_key(&run.id));assert!(state.history(run.id).is_err());
    assert_eq!(lib.catalog_append(s,u(1),&cmd).unwrap(),a);
    write.expected_revision=1;write.byte_offset=3;
    assert!(lib.save_fenced_checkpoint(&lease,&write).is_err());
    assert!(lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(3),expected:draft.clone(),supersedes:None}).is_err());
    assert!(lib.claim_history_producer(&ProducerClaim{scope:s,edition,run_start:run.id,session:u(501),expected_generation:1}).is_err());
    assert_eq!(lib.history_draft(s,edition).unwrap(),Some(draft.clone()));
    let records=lib.mixed_records(s).unwrap();let snap=dir.path().join("snap");
    let report=lib.backup(&snap).unwrap();assert_eq!((report.quarantined_drafts,report.quarantined_producers),(1,1));
    assert_eq!(Library::verify_backup(&snap).unwrap(),report);
    let target=dir.path().join("restore");let restored=Library::restore_backup(&snap,&target).unwrap();
    assert_eq!((restored.quarantined_drafts,restored.quarantined_producers),(1,1));
    let mut copy=Library::open(&target).unwrap();assert_eq!(copy.mixed_records(s).unwrap(),records);
    assert_eq!(copy.mixed_replay(s).unwrap(),state);assert_eq!(copy.history_draft(s,edition).unwrap(),Some(draft));
    assert!(copy.history_producer(s,edition).is_err());
    let new=copy.init_history().unwrap();assert_ne!(new,s);
    // Explicit new catalog identity, not automatic promotion of a winner.
    assert_eq!(copy.catalog_append(new,u(1),&local_create(work(2),"reviewed new")).unwrap().fact.id.seq,1);
    assert_eq!(copy.mixed_records(s).unwrap(),records);
    let archived=copy.backup(dir.path().join("archived")).unwrap();
    assert_eq!((archived.quarantined_drafts,archived.quarantined_producers),(1,1));
}

#[test]
fn collision_snapshot_exception_does_not_accept_wrong_run_coordinate_or_unrelated_pending(){
    for fault in 0..2{
        let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
        fs::write(&source,b"abcdefghij").unwrap();let mut lib=Library::open(&root).unwrap();
        let book=lib.import_txt(&source).unwrap();let edition=Uuid::parse_str(&book.edition_id).unwrap();
        let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();let s=lib.init_history().unwrap();
        lib.catalog_append(s,u(1),&local_create(work(1),"local")).unwrap();
        let run=lib.history_append(s,u(2),&LocalHistoryCommand::Record(start(s,id(90,1),profile,edition).event)).unwrap();
        lib.save_history_checkpoint(&DraftWrite{scope:s,edition,run_start:run.id,session:u(501),byte_offset:2,expected_revision:0}).unwrap();
        lib.mixed_store(s,&[bytes(&create(s,id(20,1),work(1),None,"remote"))]).unwrap();
        let db=Connection::open(root.join("library.db")).unwrap();
        if fault==0{
            // Structurally well-formed record with valid checksum but wrong hash.
            let mut altered=run.clone();
            if let Event::RunStarted{space,..}=&mut altered.event{space.resource_hash=[0;32];}
            let record=encode_operation(&altered).unwrap();let digest=Sha256::digest(&record);
            db.execute("UPDATE history_operation SET record=?1,digest=?2 WHERE origin=?3 AND seq=?4",
                params![record,digest.as_slice(),run.id.origin.as_bytes().as_slice(),run.id.seq as i64]).unwrap();
        }else{
            // The unrelated pending run is not part of collision closure.
            let pending=start(s,id(30,2),profile,edition);let record=encode_operation(&pending).unwrap();let digest=Sha256::digest(&record);
            db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,2,?4,?5)",
                params![s.library.as_bytes().as_slice(),s.epoch.as_bytes().as_slice(),u(30).as_bytes().as_slice(),record,digest.as_slice()]).unwrap();
            db.execute("UPDATE history_draft SET run_origin=?1,run_seq=2",[u(30).as_bytes().as_slice()]).unwrap();
        }
        drop(db);
        assert!(lib.backup(dir.path().join("invalid")).is_err());
    }
}
