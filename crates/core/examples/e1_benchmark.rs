//! Reference workload for local draft saves at increasing journal sizes.
//! Measurements include SQLite FULL commit, owner-side validation and CAS
//! checkpoint cache. No network, Android or production SLA implied.
use homelibrary_core::{Library,history::*};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs,time::{Duration,Instant}};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn distribution(label:&str,size:usize,mut times:Vec<Duration>){
    times.sort_unstable();
    let rank=|percent:usize|times[(times.len()*percent).div_ceil(100)-1].as_secs_f64()*1000.0;
    println!("E1_METRIC {label} records={size} n={} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",times.len(),rank(50),rank(95),rank(100));
}
fn main()->Result<(),Box<dyn std::error::Error>>{
    let dir=tempdir()?;let source=dir.path().join("book.txt");let root=dir.path().join("live");
    let bytes=vec![b'a';64*1024];fs::write(&source,&bytes)?;
    let mut lib=Library::open(&root)?;
    let book=lib.import_txt(&source)?;let edition=Uuid::parse_str(&book.edition_id)?;
    let profile=Uuid::parse_str(&lib.identity()?.profile_id)?;let scope=lib.init_history()?;
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition,resource_hash:Sha256::digest(&bytes).into(),byte_len:bytes.len() as u64}
    }))?;
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition,run_start:run.id,session:u(200),expected_generation:0})?;
    let mut w=DraftWrite{scope,edition,run_start:run.id,session:u(200),byte_offset:0,expected_revision:0};
    let mut inserted=1;
    let remote=u(300);
    for size in [1usize,256,1024,4000]{
        while inserted<size{
            let batch=(inserted..size.min(inserted+MAX_JOURNAL_BATCH)).map(|seq|{
                encode_operation(&Operation{scope,id:OpId{origin:remote,seq:seq as u64},schema:OP_SCHEMA,
                    delivery:BTreeMap::new(),event:Event::PositionRecorded{run_start:run.id,session:u(301),
                        byte_offset:seq as u64,kind:PositionKind::Active,supersedes:None}})
            }).collect::<Result<Vec<_>,_>>()?;
            inserted+=lib.history_store(scope,&batch)?.inserted;
        }
        let start=Instant::now();
        let state=lib.history_replay(scope)?;
        assert_eq!(state.accepted.len(),size);
        println!("E1_METRIC full_replay records={size} elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);
        // Reopen for each cold sample so both run and CAS caches are empty.
        drop(lib);lib=Library::open(&root)?;
        let start=Instant::now();w.byte_offset+=1;
        let draft=lib.save_fenced_checkpoint(&lease,&w)?;
        println!("E1_METRIC cold_save records={size} elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);
        w.expected_revision=draft.checkpoint.revision;
        let mut times=Vec::new();
        for _ in 0..100{
            w.byte_offset+=1;
            let start=Instant::now();
            let saved=lib.save_fenced_checkpoint(&lease,&w)?;
            times.push(start.elapsed());
            w.expected_revision=saved.checkpoint.revision;
        }
        distribution("warm_save",size,times);
        assert_eq!(lib.history_records(scope)?.len(),size);
        assert_eq!(lib.resume(&book.edition_id)?.revision,w.expected_revision);
    }
    let draft=lib.history_draft(scope,edition)?.expect("pending draft");
    let start=Instant::now();
    let published=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(2),expected:draft,supersedes:None})?;
    assert_eq!(published.id.seq,2);
    println!("E1_METRIC freeze records=4000 elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);
    assert_eq!(lib.history_records(scope)?.len(),4001);
    assert!(lib.history_draft(scope,edition)?.is_none());
    drop(lib);
    let lib=Library::open(root)?;
    assert_eq!(lib.resume(&book.edition_id)?.revision,w.expected_revision);
    assert_eq!(lib.history_replay(scope)?.accepted.len(),4001);
    if let Ok(status)=fs::read_to_string("/proc/self/status"){
        for line in status.lines().filter(|s|s.starts_with("VmHWM:")||s.starts_with("VmRSS:")){println!("E1_RSS {line}");}
    }
    println!("E1_RESULT ok");
    Ok(())
}
