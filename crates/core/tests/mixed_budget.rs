use homelibrary_core::{Library,catalog::*,history::*,mixed_journal::*};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn entity(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn cat(scope:Scope,key:OpId,event:CatalogEvent)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:key,event},delivery:BTreeMap::new()})
}
fn create(scope:Scope,seq:u64,count:usize)->MixedOperation{
    let fields=[Field::Title,Field::Author,Field::Series,Field::Volume,Field::Description]
        .into_iter().take(count).map(|f|(f,Value::Text("x".repeat(MAX_METADATA_TEXT_BYTES)))).collect();
    cat(scope,id(10,seq),CatalogEvent::Create{entity:entity(1000+seq as u128),parent:None,fields})
}
fn bytes(op:&MixedOperation)->Vec<u8>{encode_mixed(op).unwrap()}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn append(lib:&mut Library,scope:Scope,records:&[Vec<u8>],chunk:usize){
    for batch in records.chunks(chunk){assert_eq!(lib.mixed_store(scope,batch).unwrap().inserted,batch.len());}
}
#[test]
fn value_budget_exact_limit_and_duplicate_and_overflow_rollback(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let units=MAX_CATALOG_VALUE_BYTES/MAX_METADATA_TEXT_BYTES;
    let full=units/5;let tail=units%5;
    let records=(1..=full).map(|n|bytes(&create(scope,n as u64,5))).collect::<Vec<_>>();
    append(&mut lib,scope,&records,32);
    let last=bytes(&create(scope,full as u64+1,tail));
    let extra=bytes(&create(scope,full as u64+2,1));
    assert!(lib.mixed_store(scope,&[last.clone(),extra.clone()]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),full);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&last)).unwrap().inserted,1);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&last)).unwrap().duplicates,1);
    assert!(lib.mixed_store(scope,&[extra]).is_err());
    assert!(lib.mixed_replay(scope).unwrap().is_complete());
    let state=lib.mixed_replay(scope).unwrap();
    let standalone=project_catalog(scope,state.accepted().values().filter_map(|op|match op{
        MixedOperation::Catalog(c)=>Some(c.fact.clone()),_=>None})).unwrap();
    assert_eq!(state.catalog(),Some(&standalone));
}

fn patch(scope:Scope,seq:u64,refs:usize)->MixedOperation{
    // One generation plus N distinct observed references, all absent.
    // These are pending facts, so no semantic acceptance is implied.
    cat(scope,id(10,seq),CatalogEvent::Patch{entity:entity(50),generation:id(90,1),
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,
            observed:(100..100+refs as u128).map(|n|id(n,1)).collect()})])})
}
#[test]
fn semantic_edge_budget_counts_pending_and_matches_catalog_projection(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    let full=MAX_CATALOG_EDGES/65;let remainder=MAX_CATALOG_EDGES%65;
    let records=(1..=full).map(|n|bytes(&patch(scope,n as u64,64))).collect::<Vec<_>>();
    append(&mut lib,scope,&records,64);
    let last=bytes(&patch(scope,full as u64+1,remainder-1));
    let extra=bytes(&patch(scope,full as u64+2,0));
    assert!(lib.mixed_store(scope,&[last.clone(),extra.clone()]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),full);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&last)).unwrap().inserted,1);
    let state=lib.mixed_replay(scope).unwrap();
    assert_eq!(state.pending().len(),full+1);
    assert!(state.catalog().is_none());
    assert!(lib.mixed_store(scope,&[extra]).is_err());
}

fn many_dependencies(scope:Scope,seq:u64)->Operation{
    let candidates=(100..164).map(|n|id(n,1)).collect::<BTreeSet<_>>();
    Operation{scope,id:id(10,seq),schema:OP_SCHEMA,
        delivery:(300..332).map(|n|(u(n),1)).collect(),
        event:Event::ResumeChosen{run_start:id(99,1),policy:RESUME_POLICY,
            selected:id(100,1),candidates,supersedes_choices:(200..264).map(|n|id(n,1)).collect()}}
}
#[test]
fn pure_history_keeps_legacy_limits_and_transition_to_mixed_refuses_overflow(){
    let scope=scope();
    // 1700 * 162 distinct dependencies exceeds the mixed edge budget,
    // but remains inside the historical per-record/operation limits.
    let ops=(1..=1700).map(|n|many_dependencies(scope,n)).collect::<Vec<_>>();
    let old=replay(scope,ops.clone()).unwrap();
    let state=replay_mixed(scope,ops.iter().cloned().map(MixedOperation::from)).unwrap();
    assert_eq!(state.pending(),&old.pending);
    assert_eq!(state.frontier(),&old.frontier);
    assert_eq!(replay_mixed(scope,ops.into_iter().map(MixedOperation::from)
        .chain([create(scope,1701,1)])),Err(MixedError::Capacity));
}
#[test]
fn mixed_scope_legacy_ingress_obeys_common_edge_budget(){
    let dir=tempdir().unwrap();let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
    // With no catalog the legacy records can be stored. Transition fails
    // without modifying the already persisted history.
    let records=(1..=1700).map(|n|encode_operation(&many_dependencies(scope,n)).unwrap()).collect::<Vec<_>>();
    for batch in records.chunks(64){lib.history_store(scope,batch).unwrap();}
    let new=bytes(&create(scope,1701,1));
    assert!(lib.mixed_store(scope,&[new]).is_err());
    assert_eq!(lib.history_records(scope).unwrap(),records);
    assert_eq!(lib.mixed_replay(scope).unwrap().pending().len(),1700);
    let index=lib.rebuild_journal_index(scope).unwrap();
    assert_eq!(index.records,1700);assert_eq!(index.catalog_records,0);assert!(index.required_edges>MAX_MIXED_EDGES);
    assert!(index.fits_replay_budget);assert_eq!(lib.verify_journal_index(scope).unwrap(),index);

    let dir2=tempdir().unwrap();let mut lib=Library::open(dir2.path()).unwrap();let scope=lib.init_history().unwrap();
    let catalog=bytes(&create(scope,1,1));
    lib.mixed_store(scope,&[catalog]).unwrap();
    // 162 distinct dependencies per record, including same-origin predecessor.
    let full=MAX_MIXED_EDGES/162;
    let records=(2..=full as u64+1).map(|n|encode_operation(&many_dependencies(scope,n)).unwrap()).collect::<Vec<_>>();
    for batch in records.chunks(64){lib.history_store(scope,batch).unwrap();}
    let extra=encode_operation(&many_dependencies(scope,full as u64+2)).unwrap();
    assert!(lib.history_store(scope,&[extra]).is_err());
    assert_eq!(lib.mixed_replay(scope).unwrap().pending().len(),full);
}

#[test]
fn previously_overbudget_evidence_remains_exportable_and_duplicate_retry_works(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
    // Simulate older experimental storage using direct SQL only in this test.
    let db=Connection::open(root.join("library.db")).unwrap();
    let full=MAX_CATALOG_VALUE_BYTES/(5*MAX_METADATA_TEXT_BYTES)+1;
    let tx=db.unchecked_transaction().unwrap();
    for seq in 1..=full{
        let record=bytes(&create(scope,seq as u64,5));let digest=Sha256::digest(&record);
        tx.execute("INSERT INTO history_operation VALUES (?1,?2,?3,?4,?5,?6)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
                u(10).as_bytes().as_slice(),seq as i64,record,digest.as_slice()]).unwrap();
    }
    tx.commit().unwrap();drop(db);
    let records=lib.mixed_records(scope).unwrap();assert_eq!(records.len(),full);
    assert!(lib.mixed_replay(scope).is_err());
    let index=lib.rebuild_journal_index(scope).unwrap();assert_eq!(index.records,full);
    assert!(index.value_bytes>MAX_CATALOG_VALUE_BYTES);assert!(!index.fits_replay_budget);
    assert_eq!(lib.verify_journal_index(scope).unwrap(),index);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&records[0])).unwrap().duplicates,1);
    assert!(lib.mixed_store(scope,&[bytes(&create(scope,full as u64+1,1))]).is_err());
    let snap=dir.path().join("snap");lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    let target=dir.path().join("restore");Library::restore_backup(&snap,&target).unwrap();
    let copy=Library::open(target).unwrap();
    assert_eq!(copy.mixed_records(scope).unwrap(),records);assert!(copy.mixed_replay(scope).is_err());
}

#[cfg(feature="long-lived-journal")]
#[test]
fn expanded_history_graph_exact_ceiling_and_overflow_rollback(){
    use std::{time::Instant,fs};
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
    // Preserve the maximal legacy v13 graph shape: 4096 choices, 162
    // distinct dependencies per row except the first (no predecessor).
    // Missing references deliberately keep these records pending.
    let records=(1..=4096).map(|n|encode_operation(&many_dependencies(scope,n)).unwrap()).collect::<Vec<_>>();
    let extra=|seq:u64|extra_record(scope,seq);
    let t=Instant::now();
    for batch in records.chunks(MAX_JOURNAL_BATCH){lib.history_store(scope,batch).unwrap();}
    let inventory=lib.retention_inventory().unwrap();
    assert_eq!(inventory.entries[0].required_edges,MAX_HISTORY_REQUIRED_EDGES-1);
    println!("HISTORY_GRAPH ingest_legacy_ms={:.3}",t.elapsed().as_secs_f64()*1000.);
    let last=extra(4097);let overflow=extra(4098);
    // Two new records together cross the graph ceiling. The transaction
    // must roll both back, despite ample room under the expanded count cap.
    assert!(lib.history_store(scope,&[last.clone(),overflow.clone()]).is_err());
    assert_eq!(lib.history_records(scope).unwrap(),records);
    assert_eq!(lib.history_store(scope,std::slice::from_ref(&last)).unwrap().inserted,1);
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&last)).unwrap().duplicates,1);
    let at_cap=lib.history_records(scope).unwrap();
    let report=lib.retention_inventory().unwrap();
    assert_eq!(report.records.used,4097);
    assert_eq!(report.entries[0].required_edges,MAX_HISTORY_REQUIRED_EDGES);
    assert_eq!(report.entries[0].required_edge_limit,MAX_HISTORY_REQUIRED_EDGES);
    assert!(report.entries[0].fits_replay_budget);
    assert!(lib.history_store(scope,std::slice::from_ref(&overflow)).is_err());
    assert!(lib.mixed_store(scope,std::slice::from_ref(&overflow)).is_err());
    assert_eq!(lib.history_records(scope).unwrap(),at_cap);
    let t=Instant::now();
    let legacy=lib.history_replay(scope).unwrap();
    assert_eq!(legacy.pending.len(),4097);
    println!("HISTORY_GRAPH legacy_replay_ms={:.3}",t.elapsed().as_secs_f64()*1000.);
    let t=Instant::now();
    let mixed=lib.mixed_replay(scope).unwrap();
    assert_eq!(mixed.pending(),&legacy.pending);assert_eq!(mixed.frontier(),&legacy.frontier);
    assert_eq!(mixed.pending().values().map(BTreeSet::len).sum::<usize>(),MAX_HISTORY_REQUIRED_EDGES);
    println!("HISTORY_GRAPH mixed_replay_ms={:.3}",t.elapsed().as_secs_f64()*1000.);
    drop(mixed);drop(legacy);
    // Deduplicate before budget accounting; one additional distinct edge
    // must fail identically in both reference implementations.
    let ops=at_cap.iter().map(|b|decode_operation(scope,b).unwrap()).collect::<Vec<_>>();
    let duplicate=ops[0].clone();
    assert!(replay(scope,ops.iter().cloned().chain([duplicate])).is_ok());
    let extra=decode_operation(scope,&overflow).unwrap();
    assert!(matches!(replay(scope,ops.iter().cloned().chain([extra.clone()])),Err(ReplayError::Capacity)));
    assert!(matches!(replay_mixed(scope,ops.into_iter().chain([extra]).map(MixedOperation::from)),Err(MixedError::Capacity)));
    // A previous experimental source over the new graph limit remains
    // losslessly exportable and duplicate-only retries remain possible.
    let db=Connection::open(root.join("library.db")).unwrap();
    let digest=Sha256::digest(&overflow);
    db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,4098,?4,?5)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
            u(10).as_bytes().as_slice(),overflow,digest.as_slice()]).unwrap();drop(db);
    let over=lib.mixed_records(scope).unwrap();assert_eq!(over.len(),4098);
    let report=lib.retention_inventory().unwrap();
    assert_eq!(report.entries[0].required_edges,MAX_HISTORY_REQUIRED_EDGES+1);
    assert!(!report.entries[0].fits_replay_budget);
    assert!(lib.history_replay(scope).is_err());assert!(lib.mixed_replay(scope).is_err());
    assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&last)).unwrap().duplicates,1);
    assert!(lib.history_store(scope,&[extra_record(scope,4099)]).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),over);
    if let Ok(status)=fs::read_to_string("/proc/self/status"){
        for line in status.lines().filter(|l|l.starts_with("VmRSS:")||l.starts_with("VmHWM:")){
            println!("HISTORY_GRAPH {line}");
        }
    }
    println!("HISTORY_GRAPH ok edges={MAX_HISTORY_REQUIRED_EDGES}");
}

#[cfg(feature="long-lived-journal")]
fn extra_record(scope:Scope,seq:u64)->Vec<u8>{
    encode_operation(&Operation{scope,id:id(10,seq),schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::RunStarted{profile:u(1),run:u(10000+seq as u128),kind:RunKind::Initial,
            space:TextSpace{edition:u(2),resource_hash:[1;32],byte_len:100}}}).unwrap()
}
