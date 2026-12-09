//! Real mixed durable workload (not a device or production SLA).
use homelibrary_core::{Library,catalog::*,history::*,mixed_journal::*};
use std::{collections::{BTreeMap,BTreeSet},fs,time::Instant};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn metric(label:&str,start:Instant,records:usize){
    println!("MIXED_METRIC {label} records={records} elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);
}
fn main()->Result<(),Box<dyn std::error::Error>>{
    let dir=tempdir()?;let root=dir.path().join("live");let mut lib=Library::open(&root)?;let scope=lib.init_history()?;
    let key=|seq|OpId{origin:u(10),seq};
    let mut batch=Vec::new();let mut encoded_bytes=0usize;let start=Instant::now();
    for i in 0..1000u64{
        let base=i*4+1;let work=EntityId{kind:EntityKind::Work,id:u(1000+i as u128)};
        let c=|id,event|MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
            fact:CatalogFact{scope,id,event},delivery:BTreeMap::new()});
        let h=|id,event|MixedOperation::History(Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event});
        let ops=[
            c(key(base),CatalogEvent::Create{entity:work,parent:None,fields:BTreeMap::from([
                (Field::Title,Value::Text(format!("Book {i}"))),(Field::Description,Value::Text("x".repeat(2048)))])}),
            h(key(base+1),Event::RunStarted{profile:u(20),run:u(2000+i as u128),kind:RunKind::Initial,
                space:TextSpace{edition:u(3000+i as u128),resource_hash:[7;32],byte_len:100}}),
            c(key(base+2),CatalogEvent::Patch{entity:work,generation:key(base),fields:BTreeMap::from([
                (Field::Description,FieldPatch{value:Some(Value::Text("y".repeat(2048))),observed:BTreeSet::from([key(base)])})])}),
            h(key(base+3),Event::PositionRecorded{run_start:key(base+1),session:u(21),byte_offset:50,kind:PositionKind::Active,supersedes:None}),
        ];
        for op in ops{
            let record=encode_mixed(&op)?;encoded_bytes+=record.len();batch.push(record);
            if batch.len()==MAX_JOURNAL_BATCH{
                assert_eq!(lib.mixed_store(scope,&batch)?.inserted,batch.len());batch.clear();
            }
        }
    }
    if !batch.is_empty(){assert_eq!(lib.mixed_store(scope,&batch)?.inserted,batch.len());}
    metric("ingest_including_encode",start,4000);println!("MIXED_BYTES {encoded_bytes}");
    drop(lib);let mut lib=Library::open(&root)?;
    let start=Instant::now();let state=lib.mixed_replay(scope)?;
    assert!(state.is_complete());assert_eq!(state.catalog().unwrap().entities.len(),1000);
    assert_eq!(state.accepted().len(),4000);metric("cold_replay",start,4000);
    assert_eq!(state.history(key(3998))?.recommendation,Recommendation::Auto{candidate:key(4000),byte_offset:50,reason:ResumeReason::SingleActive});
    drop(state);
    let cmd=LocalCatalogCommand::Patch{target:EditTarget{entity:EntityId{kind:EntityKind::Work,id:u(1000)},
        generation:key(1),parent_generation:None},fields:BTreeMap::from([(Field::Title,FieldPatch{
        value:Some(Value::Text("renamed".into())),observed:BTreeSet::from([key(1)])})])};
    let start=Instant::now();let op=lib.catalog_append(scope,u(50),&cmd)?;
    metric("local_edit",start,4000);assert_eq!(op.fact.id.seq,1);
    let start=Instant::now();assert_eq!(lib.catalog_append(scope,u(50),&cmd)?,op);metric("retry",start,4001);
    let state=lib.mixed_replay(scope)?;assert_eq!(state.accepted().len(),4001);assert!(state.is_complete());drop(state);
    if let Ok(status)=fs::read_to_string("/proc/self/status"){
        for line in status.lines().filter(|s|s.starts_with("VmHWM:")||s.starts_with("VmRSS:")){println!("MIXED_RSS {line}");}
    }
    println!("MIXED_RESULT ok");Ok(())
}
