//! Synthetic long-lived mixed journal; real storage, authoring, backup and
//! restore. Run only with --features long-lived-journal in release mode.
//! Received fixtures are not a network/authentication test or real usage data.
use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs,path::Path,time::Instant};
use tempfile::tempdir;
use uuid::Uuid;
type Result<T=()>=std::result::Result<T,Box<dyn std::error::Error>>;
const BOOKS:usize=300;
const TEXT:&str="Hello, мир!";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(seq:u64)->OpId{OpId{origin:u(99),seq}}
fn metric(name:&str,n:usize,t:Instant){
    println!("LONG_METRIC name={name} records={n} elapsed_ms={:.3}",t.elapsed().as_secs_f64()*1000.);
}
fn rss(stage:&str){
    if let Ok(status)=fs::read_to_string("/proc/self/status"){
        for line in status.lines().filter(|l|l.starts_with("VmRSS:")||l.starts_with("VmHWM:")){
            println!("LONG_RSS stage={stage} {line}");
        }
    }
}
fn catalog(scope:Scope,seq:u64,event:CatalogEvent)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:key(seq),event},delivery:BTreeMap::new()})
}
fn history(scope:Scope,seq:u64,event:Event)->MixedOperation{
    Operation{scope,id:key(seq),schema:OP_SCHEMA,event,delivery:BTreeMap::new()}.into()
}
fn sample(lib:&Library,scope:Scope,n:usize,anchor:OpId)->Result{
    let t=Instant::now();let state=lib.mixed_replay(scope)?;
    metric("replay",n,t);
    assert!(state.is_complete());assert_eq!(state.accepted().len(),n);
    let t=Instant::now();let view=state.history(anchor)?;
    assert!(matches!(view.recommendation,Recommendation::Auto{..}));
    metric("history_view",n,t);
    drop(state);
    let inventory=lib.retention_inventory()?;
    let r=&inventory.entries[0];
    assert!(r.fits_replay_budget);assert_eq!(inventory.records.used,n);
    println!("LONG_USAGE records={n} encoded={} metadata={} catalog={} required_edges={}",
        r.encoded_bytes,r.metadata.used,r.catalog_records,r.required_edges);
    rss("sample");Ok(())
}
struct Ingest<'a>{
    lib:&'a mut Library,scope:Scope,anchor:OpId,seq:u64,batch:Vec<Vec<u8>>,base:usize,
}
impl Ingest<'_>{
    fn flush(&mut self)->Result{
        if !self.batch.is_empty(){
            assert_eq!(self.lib.mixed_store(self.scope,&self.batch)?.inserted,self.batch.len());
            self.batch.clear();
        }
        Ok(())
    }
    fn put(&mut self,op:MixedOperation)->Result{
        assert_eq!(op.id(),key(self.seq));
        self.batch.push(encode_mixed(&op)?);self.seq+=1;
        let n=self.base+self.seq as usize-1;
        if self.batch.len()==MAX_JOURNAL_BATCH||[4096,8192,16384,MAX_JOURNAL_RECORDS-2].contains(&n){
            self.flush()?;
        }
        if [4096,8192,16384,MAX_JOURNAL_RECORDS-2].contains(&n){
            sample(self.lib,self.scope,n,self.anchor)?;
        }
        Ok(())
    }
}
fn disk_bytes(root:&Path)->Result<u64>{
    let mut total=0;
    for name in ["library.db","library.db-wal","library.db-shm"]{
        match fs::metadata(root.join(name)){
            Ok(m)=>total+=m.len(),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(total)
}
fn main()->Result{
    assert_eq!(MAX_JOURNAL_RECORDS,32768,"enable long-lived-journal");
    let dir=tempdir()?;let root=dir.path().join("live");let source=dir.path().join("book.txt");
    fs::write(&source,TEXT)?;
    let mut lib=Library::open(&root)?;let book=lib.import_txt(&source)?;let scope=lib.init_history()?;
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id)?,
        resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2))?;
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial)?;
    let p=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None}))?;
    assert_eq!(lib.retention_inventory()?.records.used,4);
    let remote=MAX_JOURNAL_RECORDS-6;
    let start=Instant::now();
    let mut ingest=Ingest{lib:&mut lib,scope,anchor:anchor.id,seq:1,batch:Vec::new(),base:4};
    // 300 metadata pairs, 300 independent runs, then repeated explicit
    // positions/traversals. Each run has one same-origin lineage.
    for i in 0..BOOKS{
        let count=remote/BOOKS+usize::from(i<remote%BOOKS);
        let work=EntityId{kind:EntityKind::Work,id:u(1000+i as u128)};
        let edition=EntityId{kind:EntityKind::Edition,id:u(2000+i as u128)};
        let s=ingest.seq;
        ingest.put(catalog(scope,s,CatalogEvent::Create{entity:work,parent:None,fields:BTreeMap::from([
            (Field::Title,Value::Text(format!("Book {i}"))),(Field::Description,Value::Text("x".repeat(256)))])}))?;
        ingest.put(catalog(scope,s+1,CatalogEvent::Create{entity:edition,parent:Some(key(s)),
            fields:BTreeMap::from([(Field::Title,Value::Text(format!("Edition {i}")))])}))?;
        let run=key(s+2);
        ingest.put(history(scope,s+2,Event::RunStarted{profile:u(10),run:u(3000+i as u128),kind:RunKind::Initial,
            space:TextSpace{edition:edition.id,resource_hash:[7;32],byte_len:1_000_000}}))?;
        let mut previous=None;
        for j in 0..count-3{
            let seq=ingest.seq;let offset=(j as u64+1)*100;
            let event=if j%2==0{Event::PositionRecorded{run_start:run,session:u(4000+i as u128),
                byte_offset:offset,kind:PositionKind::Active,supersedes:previous}}
            else{Event::TraversalRecorded{run_start:run,session:u(4000+i as u128),
                interval:Interval{start:offset-100,end:offset},supersedes:previous}};
            ingest.put(history(scope,seq,event))?;
            previous=Some(key(seq));
        }
    }
    ingest.flush()?;assert_eq!(ingest.seq,remote as u64+1);
    metric("ingest_with_samples",remote,start);
    let t=Instant::now();
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),expected_generation:0})?;
    metric("producer_claim",MAX_JOURNAL_RECORDS-2,t);
    let t=Instant::now();
    let draft=lib.save_fenced_checkpoint(&lease,&DraftWrite{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),byte_offset:9,expected_revision:0})?;
    metric("draft_save",MAX_JOURNAL_RECORDS-2,t);
    let freeze=FreezeDraft{request:u(7),expected:draft,supersedes:Some(p.id)};
    let t=Instant::now();let frozen=lib.freeze_fenced_draft(&lease,&freeze)?;
    metric("freeze",MAX_JOURNAL_RECORDS-1,t);
    let t=Instant::now();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id)?;
    let command=CatalogSharedChoice{request:u(8),edition:space.edition,anchor:anchor.id,
        intent:view.prepare_shared_choice(&view.history.choice_context(),frozen.id)?};
    metric("verified_shared_read",MAX_JOURNAL_RECORDS-1,t);
    let t=Instant::now();let choice=lib.choose_catalog_shared_resume(&command)?;
    metric("shared_choice_commit",MAX_JOURNAL_RECORDS,t);
    let t=Instant::now();assert_eq!(lib.choose_catalog_shared_resume(&command)?,choice);
    metric("shared_choice_retry_at_cap",MAX_JOURNAL_RECORDS,t);
    let t=Instant::now();assert_eq!(lib.freeze_fenced_draft(&lease,&freeze)?,frozen);
    metric("freeze_retry_at_cap",MAX_JOURNAL_RECORDS,t);
    sample(&lib,scope,MAX_JOURNAL_RECORDS,anchor.id)?;
    let source=lib.mixed_records(scope)?;
    let duplicate=encode_mixed(&history(scope,3,Event::RunStarted{profile:u(10),run:u(3000),kind:RunKind::Initial,
        space:TextSpace{edition:u(2000),resource_hash:[7;32],byte_len:1_000_000}}))?;
    assert_eq!(lib.mixed_store(scope,&[duplicate])?.duplicates,1);
    let overflow=encode_mixed(&history(scope,remote as u64+1,Event::RunStarted{profile:u(10),run:u(9999),
        kind:RunKind::Initial,space:TextSpace{edition:u(9998),resource_hash:[9;32],byte_len:100}}))?;
    assert!(lib.mixed_store(scope,&[overflow]).is_err());assert_eq!(lib.mixed_records(scope)?,source);
    let report=lib.retention_inventory()?;
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id)?;
    assert_eq!(view.history.recommendation,Recommendation::Auto{candidate:frozen.id,byte_offset:9,
        reason:ResumeReason::ExplicitChoice});
    println!("LONG_DISK live_sqlite_and_wal_bytes={}",disk_bytes(&root)?);
    let backup=dir.path().join("backup");let restored=dir.path().join("restored");
    let t=Instant::now();lib.backup(&backup)?;metric("backup",MAX_JOURNAL_RECORDS,t);
    let t=Instant::now();Library::verify_backup(&backup)?;metric("verify_backup",MAX_JOURNAL_RECORDS,t);
    let t=Instant::now();Library::restore_backup(&backup,&restored)?;metric("restore",MAX_JOURNAL_RECORDS,t);
    let copy=Library::open(&restored)?;
    assert_eq!(copy.mixed_records(scope)?,source);
    assert_eq!(copy.retention_inventory()?.entries[0].source_digest,report.entries[0].source_digest);
    assert!(!copy.retention_inventory()?.entries[0].entry.active);
    assert_eq!(copy.mixed_replay(scope)?.verified_initial(anchor.id,TEXT.as_bytes())?,view.history);
    drop(copy);drop(lib);
    let t=Instant::now();let rt=Runtime::start(&root,RuntimeConfig::default())?;
    let h=rt.handle();
    assert_eq!(h.catalog_shared_reading_state(scope,space.edition,anchor.id)?.wait()?,view);
    metric("reopen_runtime_verified_read",MAX_JOURNAL_RECORDS,t);
    assert_eq!(h.choose_catalog_shared_resume(command)?.wait()?,choice);
    assert_eq!(h.mixed_records(scope)?.wait()?,source);
    rt.shutdown()?;
    rss("final");
    println!("LONG_RESULT ok records={MAX_JOURNAL_RECORDS} synthetic_books={BOOKS}");
    Ok(())
}
