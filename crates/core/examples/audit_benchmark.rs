//! Reproducible E1 audit workloads. Synthetic Linux measurements, not SLA.
//! Each mode runs in a separate process to isolate high-water memory.
use homelibrary_core::{Library,Runtime,RuntimeConfig,catalog::*,history::*,mixed_journal::*};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs,path::Path,time::{Duration,Instant}};
use tempfile::tempdir;
use uuid::Uuid;
type Result<T=()>=std::result::Result<T,Box<dyn std::error::Error>>;
const LARGE:usize=16*1024*1024;
const RETAINED_BYTES:usize=64*1024*1024;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn work(n:u128)->EntityId{EntityId{kind:EntityKind::Work,id:u(n)}}
fn cat(scope:Scope,id:OpId,event:CatalogEvent)->MixedOperation{
    MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id,event},delivery:BTreeMap::new()})
}
fn create(scope:Scope,seq:u64,fields:Fields)->MixedOperation{
    cat(scope,id(10,seq),CatalogEvent::Create{entity:work(10000+seq as u128),parent:None,fields})
}
fn seed(len:usize)->Fields{BTreeMap::from([(Field::Title,Value::Text("x".repeat(len)))])}
fn bytes(op:MixedOperation)->Result<Vec<u8>>{Ok(encode_mixed(&op)?)}
fn metric(label:&str,start:Instant){println!("AUDIT_METRIC {label} elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);}
fn distribution(label:&str,mut samples:Vec<Duration>){
    samples.sort_unstable();let n=samples.len();
    let at=|p:usize|samples[(n*p).div_ceil(100)-1].as_secs_f64()*1000.0;
    println!("AUDIT_METRIC {label} n={n} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",at(50),at(95),at(100));
}
fn rss(stage:&str){
    if let Ok(status)=fs::read_to_string("/proc/self/status"){
        for line in status.lines().filter(|l|l.starts_with("VmRSS:")||l.starts_with("VmHWM:")){
            println!("AUDIT_RSS stage={stage} {line}");
        }
    }
}
fn push(lib:&mut Library,scope:Scope,batch:&mut Vec<Vec<u8>>,record:Vec<u8>)->Result{
    batch.push(record);if batch.len()==32{flush(lib,scope,batch)?;}Ok(())
}
fn flush(lib:&mut Library,scope:Scope,batch:&mut Vec<Vec<u8>>)->Result{
    if !batch.is_empty(){assert_eq!(lib.mixed_store(scope,batch)?.inserted,batch.len());batch.clear();}Ok(())
}
fn dense(root:&Path)->Result{
    let source=root.join("book.txt");let data=vec![b'a';LARGE];
    let hash:[u8;32]=Sha256::digest(&data).into();fs::write(&source,&data)?;drop(data);
    let live=root.join("live");let rt=Runtime::start(&live,RuntimeConfig::default())?;let h=rt.handle();
    let book=h.import_txt(&source)?.wait()?;let scope=h.init_history()?.wait()?;
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id)?,resource_hash:hash,byte_len:LARGE as u64};
    let t=Instant::now();let link=h.publish_txt_catalog(scope,space.clone(),u(1),u(2))?.wait()?;
    metric("publish_16mib_empty",t);assert_eq!(link.edition_creation.seq,2);
    rt.shutdown()?;
    let mut lib=Library::open(&live)?;let mut batch=Vec::new();let mut encoded=0;
    let start=Instant::now();
    for i in 0..1022u64{
        let seq=i*4+1;
        let fields=||BTreeMap::from([(Field::Title,Value::Text("x".repeat(4096))),
            (Field::Description,Value::Text("y".repeat(4096)))]);
        let run=Operation{scope,id:id(10,seq+2),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::RunStarted{profile:u(20),run:u(2000+i as u128),kind:RunKind::Initial,
                space:TextSpace{edition:u(4000+i as u128),resource_hash:[7;32],byte_len:100}}};
        let position=Operation{scope,id:id(10,seq+3),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::PositionRecorded{run_start:run.id,session:u(21),byte_offset:50,kind:PositionKind::Active,supersedes:None}};
        for op in [create(scope,seq,fields()),create(scope,seq+1,fields()),run.into(),position.into()]{
            let record=bytes(op)?;encoded+=record.len();push(&mut lib,scope,&mut batch,record)?;
        }
    }
    flush(&mut lib,scope,&mut batch)?;metric("dense_ingest_4088",start);
    println!("AUDIT_ENV dense_metadata_bytes={} received_encoded_bytes={encoded}",2044*8192);
    drop(lib);let lib=Library::open(&live)?;let t=Instant::now();let state=lib.mixed_replay(scope)?;
    assert!(state.is_complete());assert_eq!(state.accepted().len(),4090);
    assert_eq!(state.catalog().unwrap().entities.len(),2046);metric("dense_cold_replay_4090",t);
    drop(state);drop(lib);rss("dense_replay");
    let rt=Runtime::start(&live,RuntimeConfig::default())?;let h=rt.handle();
    let t=Instant::now();let run=h.start_catalog_run(scope,u(3),space.clone(),u(100),RunKind::Initial)?.wait()?;
    metric("strict_start_16mib_4090",t);assert_eq!(run.id.seq,3);
    let lease=h.claim_history_producer(ProducerClaim{scope,edition:space.edition,run_start:run.id,
        session:u(101),expected_generation:0})?.wait()?;
    let mut write=DraftWrite{scope,edition:space.edition,run_start:run.id,session:lease.session,byte_offset:1,expected_revision:0};
    let t=Instant::now();let mut draft=h.save_fenced_checkpoint(lease.clone(),write.clone())?.wait()?;
    metric("cold_fenced_save_16mib_4091",t);
    let mut samples=Vec::new();for _ in 0..100{
        write.byte_offset+=1;write.expected_revision=draft.checkpoint.revision;
        let t=Instant::now();draft=h.save_fenced_checkpoint(lease.clone(),write.clone())?.wait()?;samples.push(t.elapsed());
    }
    distribution("warm_fenced_save_16mib_4091",samples);
    let state=h.catalog_reading_state(scope,space.edition,run.id)?.wait()?;
    assert_eq!(state.history.recommendation,Recommendation::Incomplete);assert_eq!(state.draft,Some(draft.clone()));
    let t=Instant::now();let position=h.freeze_fenced_draft(lease,FreezeDraft{request:u(4),expected:draft,supersedes:None})?.wait()?;
    metric("freeze_dense_4091",t);assert_eq!(position.id.seq,4);
    let mut reads=Vec::new();let mut resumes=Vec::new();let mut retries=Vec::new();
    for _ in 0..10{
        let t=Instant::now();let text=h.read_catalog_txt(scope,space.edition)?.wait()?;reads.push(t.elapsed());
        assert_eq!(text.len(),LARGE);drop(text);
        let t=Instant::now();let state=h.catalog_reading_state(scope,space.edition,run.id)?.wait()?;resumes.push(t.elapsed());
        assert_eq!(state.history.recommendation,Recommendation::Auto{candidate:position.id,byte_offset:101,reason:ResumeReason::SingleActive});
        let t=Instant::now();assert_eq!(h.start_catalog_run(scope,u(3),space.clone(),u(100),RunKind::Initial)?.wait()?,run);retries.push(t.elapsed());
    }
    distribution("strict_read_16mib_4092",reads);distribution("strict_resume_16mib_4092",resumes);
    distribution("strict_start_retry_16mib_4092",retries);rss("dense_reading");
    h.rebuild_journal_index(scope)?.wait()?;
    let last=(4089..=4092).map(|seq|bytes(create(scope,seq,seed(1)))).collect::<Result<Vec<_>>>()?;
    let extra=bytes(create(scope,4093,seed(1)))?;
    assert_eq!(h.mixed_store(scope,last.clone())?.wait()?.inserted,4);
    assert_eq!(h.mixed_store(scope,vec![last[0].clone()])?.wait()?.duplicates,1);
    // This fixture deliberately reaches 4096 records, not the v14 root cap.
    // In v14 the fifth small creation is valid; test it only after the
    // original four-record diagnostic index update has been verified.
    if MAX_JOURNAL_RECORDS==4096{assert!(h.mixed_store(scope,vec![extra.clone()])?.wait().is_err());}
    let t=Instant::now();let update=h.update_journal_index(scope)?.wait()?;
    metric("dense_index_update_four",t);assert_eq!(update.inserted,4);assert_eq!(update.affected.len(),4);
    assert_eq!(update.report.records,4096);
    let state=h.mixed_replay(scope)?.wait()?;assert!(state.is_complete());assert_eq!(state.accepted().len(),4096);
    drop(state);rt.shutdown()?;rss("dense_full");
    let lib=Library::open(&live)?;let t=Instant::now();let report=lib.rebuild_journal_index(scope)?;
    metric("dense_index_build_4096",t);assert_eq!(report.records,4096);assert!(report.fits_replay_budget);
    let t=Instant::now();assert_eq!(lib.verify_journal_index(scope)?,report);metric("dense_index_verify_4096",t);
    println!("AUDIT_INDEX dense bytes={} edges={}",report.index_bytes,report.required_edges);rss("dense_index");
    if MAX_JOURNAL_RECORDS>4096{
        let mut lib=lib;
        assert_eq!(lib.mixed_store(scope,&[extra])?.inserted,1);
        assert_eq!(lib.mixed_replay(scope)?.accepted().len(),4097);
    }
    Ok(())
}
fn prefix(root:&Path)->Result{
    let mut lib=Library::open(root.join("prefix"))?;let scope=lib.init_history()?;let start=Instant::now();
    let mut samples=Vec::new();let mut last=None;
    for n in 1..=1024u64{
        let command=LocalCatalogCommand::Create{entity:work(n as u128),parent:None,fields:seed(32)};
        let t=Instant::now();let op=lib.catalog_append(scope,u(n as u128),&command)?;samples.push(t.elapsed());
        assert_eq!(op.fact.id.seq,n);last=Some((command,op));
        if [128,512,1024].contains(&n){
            let label=format!("local_append_ending_at_{n}");
            distribution(&label,std::mem::take(&mut samples));
        }
    }
    metric("local_1024_total",start);let (command,op)=last.unwrap();
    let mut samples=Vec::new();for _ in 0..100{
        let t=Instant::now();assert_eq!(lib.catalog_append(scope,u(1024),&command)?,op);samples.push(t.elapsed());
    }
    distribution("local_exact_retry_1024",samples);
    let t=Instant::now();let snap=root.join("prefix-snap");lib.backup(&snap)?;Library::verify_backup(&snap)?;
    metric("prefix_backup_and_verify_1024",t);rss("prefix");Ok(())
}
fn graph(root:&Path)->Result{
    let mut lib=Library::open(root.join("graph"))?;let scope=lib.init_history()?;let mut batch=Vec::new();
    let t=Instant::now();
    for seq in 1..=1008{
        let op=cat(scope,id(10,seq),CatalogEvent::Patch{entity:work(1),generation:id(90,1),
            fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,
                observed:(100..164).map(|n|id(n,1)).collect()})])});
        push(&mut lib,scope,&mut batch,bytes(op)?)?;
    }
    let many=|seq|Operation{scope,id:id(20,seq),schema:OP_SCHEMA,
        delivery:(300..332).map(|n|(u(n),1)).collect(),
        event:Event::ResumeChosen{run_start:id(99,1),policy:RESUME_POLICY,selected:id(100,1),
            candidates:(100..164).map(|n|id(n,1)).collect::<BTreeSet<_>>(),
            supersedes_choices:(200..264).map(|n|id(n,1)).collect()}};
    for seq in 1..=1206{push(&mut lib,scope,&mut batch,encode_operation(&many(seq))?)?;}
    flush(&mut lib,scope,&mut batch)?;lib.rebuild_journal_index(scope)?;
    push(&mut lib,scope,&mut batch,encode_operation(&many(1207))?)?;
    flush(&mut lib,scope,&mut batch)?;metric("dense_graph_ingest",t);
    println!("AUDIT_ENV graph_catalog_edges=65520 graph_common_edges=262060");
    assert!(lib.mixed_store(scope,&[encode_operation(&many(1208))?]).is_err());
    let t=Instant::now();let update=lib.update_journal_index(scope)?;metric("graph_index_update_one",t);
    assert_eq!(update.inserted,1);assert_eq!(update.affected.len(),1);assert_eq!(update.report.required_edges,262060);
    let t=Instant::now();let state=lib.mixed_replay(scope)?;
    assert_eq!(state.pending().len(),2215);assert!(state.accepted().is_empty());assert!(state.catalog().is_none());
    metric("dense_pending_graph_replay",t);rss("graph");drop(state);
    let t=Instant::now();let report=lib.rebuild_journal_index(scope)?;metric("graph_index_build",t);
    assert_eq!(report.records,2215);assert_eq!(report.catalog_edges,65520);assert_eq!(report.required_edges,262060);assert!(report.fits_replay_budget);
    let t=Instant::now();assert_eq!(lib.verify_journal_index(scope)?,report);metric("graph_index_verify",t);
    println!("AUDIT_INDEX graph bytes={} edges={}",report.index_bytes,report.required_edges);rss("graph_index");Ok(())
}
fn sized_fields(mut payload:usize)->Fields{
    assert!((5..=5*MAX_METADATA_TEXT_BYTES).contains(&payload));let mut fields=Fields::new();
    for (i,f) in [Field::Title,Field::Author,Field::Series,Field::Volume,Field::Description].into_iter().enumerate(){
        let len=(payload-(4-i)).min(MAX_METADATA_TEXT_BYTES);
        fields.insert(f,Value::Text("x".repeat(len)));payload-=len;
    }
    assert_eq!(payload,0);fields
}
fn aggregate(root:&Path)->Result{
    let t=Instant::now();let mut live=root.join("aggregate-0");let mut total=0usize;let mut count=0usize;
    let mut old=Vec::new();
    for index in 0..4{
        let mut lib=Library::open(&live)?;let scope=lib.init_history()?;let mut batch=Vec::new();let mut seq=1u64;
        let max=bytes(create(scope,seq,sized_fields(5*MAX_METADATA_TEXT_BYTES)))?.len();
        let overhead=max-5*MAX_METADATA_TEXT_BYTES;
        if index<3{
            for _ in 0..819{
                let record=bytes(create(scope,seq,sized_fields(5*MAX_METADATA_TEXT_BYTES)))?;
                total+=record.len();count+=1;seq+=1;push(&mut lib,scope,&mut batch,record)?;
            }
        }else{
            while RETAINED_BYTES-total>2*max{
                let record=bytes(create(scope,seq,sized_fields(5*MAX_METADATA_TEXT_BYTES)))?;
                total+=record.len();count+=1;seq+=1;push(&mut lib,scope,&mut batch,record)?;
            }
            let remaining=RETAINED_BYTES-total;
            for len in [remaining/2,remaining-remaining/2]{
                let record=bytes(create(scope,seq,sized_fields(len-overhead)))?;
                assert_eq!(record.len(),len);total+=record.len();count+=1;seq+=1;
                push(&mut lib,scope,&mut batch,record)?;
            }
        }
        flush(&mut lib,scope,&mut batch)?;
        assert!(lib.mixed_replay(scope)?.is_complete());
        if index==3{
            assert_eq!(total,RETAINED_BYTES);assert!(count<MAX_JOURNAL_RECORDS);
            let records=lib.mixed_records(scope)?;assert_eq!(lib.mixed_store(scope,std::slice::from_ref(&records[0]))?.duplicates,1);
            assert!(lib.mixed_store(scope,&[bytes(create(scope,seq,seed(1)))?]).is_err());
            assert!(lib.catalog_append(scope,u(1),&LocalCatalogCommand::Create{entity:work(999999),parent:None,fields:seed(1)}).is_err());
            assert_eq!(lib.mixed_records(scope)?,records);drop(records);
            for (s,n) in &old{assert_eq!(lib.mixed_records(*s)?.iter().map(Vec::len).sum::<usize>(),*n);}
            let snap=root.join("aggregate-final-snap");let start=Instant::now();lib.backup(&snap)?;Library::verify_backup(&snap)?;
            metric("aggregate_backup_verify_64mib",start);
            println!("AUDIT_ENV aggregate_bytes={total} aggregate_records={count} scopes=4");
            metric("aggregate_total_including_restores",t);rss("aggregate_full");
        }else{
            old.push((scope,(seq as usize-1)*max));
            let snap=root.join(format!("aggregate-snap-{index}"));lib.backup(&snap)?;drop(lib);
            let next=root.join(format!("aggregate-{}",index+1));Library::restore_backup(&snap,&next)?;
            fs::remove_dir_all(&snap)?;fs::remove_dir_all(&live)?;live=next;
        }
    }
    Ok(())
}
fn profile(label:&str,shadow:&ShadowReplay){
    let p=shadow.last_profile().expect("successful shadow refresh");
    println!("AUDIT_PHASE {label} source_ms={:.3} dependency_ms={:.3} status_ms={:.3} entity_ms={:.3} reference_ms={:.3} history_ms={:.3} total_ms={:.3} compared_runs={} scanned={} partitioned={}",
        p.source_validation.as_secs_f64()*1000.0,p.dependency_analysis.as_secs_f64()*1000.0,
        p.status_evaluation.as_secs_f64()*1000.0,p.entity_projection.as_secs_f64()*1000.0,
        p.reference_replay.as_secs_f64()*1000.0,p.history_parity.as_secs_f64()*1000.0,
        p.total.as_secs_f64()*1000.0,p.compared_runs,p.reference_history_scanned,p.reference_history_partitioned);
}
fn shadow(root:&Path)->Result{
    let mut lib=Library::open(root.join("shadow"))?;let scope=lib.init_history()?;let mut batch=Vec::new();
    for i in 0..1000u128{
        let origin=100+i;let entity=work(10000+i);let a=id(origin,1);
        let create=cat(scope,a,CatalogEvent::Create{entity,parent:None,fields:seed(64)});
        let run=Operation{scope,id:id(origin,2),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::RunStarted{profile:u(20),run:u(2000+i),kind:RunKind::Initial,
                space:TextSpace{edition:u(4000+i),resource_hash:[7;32],byte_len:100}}};
        let position=Operation{scope,id:id(origin,3),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::PositionRecorded{run_start:run.id,session:u(21),byte_offset:50,kind:PositionKind::Active,supersedes:None}};
        let patch=cat(scope,id(origin,4),CatalogEvent::Patch{entity,generation:a,
            fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text("edited".into())),
                observed:BTreeSet::from([a])})])});
        for op in [create,run.into(),position.into(),patch]{push(&mut lib,scope,&mut batch,bytes(op)?)?;}
    }
    flush(&mut lib,scope,&mut batch)?;lib.rebuild_journal_index(scope)?;
    let t=Instant::now();let mut shadow=lib.begin_shadow_replay(scope)?;metric("shadow_bootstrap_4000",t);
    assert_eq!(shadow.state().accepted().len(),4000);
    let late=cat(scope,id(50,1),CatalogEvent::Patch{entity:work(10001),generation:id(101,1),
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,observed:BTreeSet::from([id(101,4)])})])});
    lib.mixed_store(scope,&[bytes(late)?])?;
    let t=Instant::now();let index=lib.update_journal_index(scope)?;metric("shadow_index_patch",t);
    let t=Instant::now();let update=lib.refresh_shadow_replay(&mut shadow,&index)?;metric("shadow_refresh_patch_with_reference",t);profile("patch",&shadow);
    assert_eq!(update.affected.len(),1);assert_eq!(update.evaluated,1);assert!(update.retracted.is_empty());
    assert_eq!(update.rebuilt_entities.len(),1);assert_eq!(update.projected_catalog_facts,3);
    println!("AUDIT_SHADOW patch affected={} evaluated={} rebuilt_entities={} projected_catalog_facts={} retracted={}",
        update.affected.len(),update.evaluated,update.rebuilt_entities.len(),update.projected_catalog_facts,update.retracted.len());
    let t=Instant::now();assert_eq!(shadow.history(id(101,2)),shadow.state().history(id(101,2)));metric("shadow_run_compare",t);
    let t=Instant::now();assert_eq!(shadow.state(),&lib.mixed_replay(scope)?);metric("shadow_full_reference_patch",t);
    let rival=cat(scope,id(5,1),CatalogEvent::Create{entity:work(10000),parent:None,fields:seed(64)});
    lib.mixed_store(scope,&[bytes(rival)?])?;
    let t=Instant::now();let index=lib.update_journal_index(scope)?;metric("shadow_index_collision",t);
    let t=Instant::now();let update=lib.refresh_shadow_replay(&mut shadow,&index)?;metric("shadow_refresh_collision_with_reference",t);profile("collision",&shadow);
    assert_eq!(update.affected.len(),5);assert_eq!(update.evaluated,2);assert_eq!(update.retracted.len(),4);
    assert_eq!(update.rebuilt_entities.len(),1);assert_eq!(update.projected_catalog_facts,0);
    assert_eq!(update.changed_runs.len(),1);
    println!("AUDIT_SHADOW collision affected={} evaluated={} rebuilt_entities={} projected_catalog_facts={} retracted={}",
        update.affected.len(),update.evaluated,update.rebuilt_entities.len(),update.projected_catalog_facts,update.retracted.len());
    let t=Instant::now();assert_eq!(shadow.state(),&lib.mixed_replay(scope)?);metric("shadow_full_reference_collision",t);
    assert!(shadow.state().catalog().is_none());rss("shadow");Ok(())
}
fn shadow_batch(root:&Path)->Result{
    let mut lib=Library::open(root.join("batch"))?;let scope=lib.init_history()?;let mut batch=Vec::new();
    for i in 0..1000u128{
        let run=Operation{scope,id:id(100+i,1),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::RunStarted{profile:u(20),run:u(2000+i),kind:RunKind::Initial,
                space:TextSpace{edition:u(4000+i),resource_hash:[7;32],byte_len:100}}};
        push(&mut lib,scope,&mut batch,bytes(run.into())?)?;
    }
    flush(&mut lib,scope,&mut batch)?;lib.rebuild_journal_index(scope)?;
    let mut shadow=lib.begin_shadow_replay(scope)?;
    for i in 0..1000u128{
        let position=Operation{scope,id:id(100+i,2),schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::PositionRecorded{run_start:id(100+i,1),session:u(21),byte_offset:50,kind:PositionKind::Active,supersedes:None}};
        push(&mut lib,scope,&mut batch,bytes(position.into())?)?;
    }
    flush(&mut lib,scope,&mut batch)?;
    let t=Instant::now();let index=lib.update_journal_index(scope)?;metric("batch_index_1000",t);
    let t=Instant::now();let report=lib.refresh_shadow_replay(&mut shadow,&index)?;metric("batch_refresh_1000_runs",t);
    assert_eq!(report.changed_runs.len(),1000);profile("batch_1000",&shadow);
    let p=shadow.last_profile().unwrap();
    assert_eq!(p.compared_runs,1000);assert_eq!(p.reference_history_scanned,2000);
    assert_eq!(p.reference_history_partitioned,2000);
    // Compare the prior per-run full inventory reference path on this exact
    // snapshot, same process/runner; not an end-to-end old version benchmark.
    let reference=lib.mixed_replay(scope)?;
    let t=Instant::now();
    for i in 0..1000u128{
        assert_eq!(shadow.history(id(100+i,1)),reference.history(id(100+i,1)));
    }
    metric("batch_old_per_run_reference_1000",t);rss("shadow_batch");Ok(())
}

fn revision_disk(root:&Path)->Result<(u64,u64)>{
    use std::os::unix::fs::MetadataExt;
    let mut logical=0u64;let mut allocated=0u64;
    for entry in fs::read_dir(root)?{
        let entry=entry?;let m=entry.metadata()?;
        if m.is_file(){
            logical+=m.len();allocated+=m.blocks()*512;
        }
    }
    Ok((logical,allocated))
}

// Dedicated processes avoid inheriting memory high-water from the earlier
// density and index benchmarks. Linux page cache is NOT cleared on reopen.
fn revision_audit(root:&Path,mode:&str)->Result{
    let live=root.join("revision");let path=live.join(".projection-revision.bin");
    let mut lib=Library::open(&live)?;let scope=lib.init_history()?;let mut batch=Vec::new();
    let mut encoded=0usize;let start=Instant::now();
    let mut put=|lib:&mut Library,op:MixedOperation|->Result{
        let record=bytes(op)?;encoded+=record.len();push(lib,scope,&mut batch,record)
    };
    let (records,accepted,pending,run_key)=match mode{
        "revision-values"|"revision-values-build"|"revision-values-session"|"revision-values-check"|"revision-values-verify"=>{
            // Exactly 16 MiB metadata and 4096 facts; 1024 independent
            // histories. One origin's contiguous prefix stays admissible.
            for i in 0..1024u64{
                let seq=i*4+1;
                let fields=||BTreeMap::from([(Field::Title,Value::Text("x".repeat(4096))),
                    (Field::Description,Value::Text("y".repeat(4096)))]);
                let run=Operation{scope,id:id(10,seq+2),schema:OP_SCHEMA,delivery:BTreeMap::new(),
                    event:Event::RunStarted{profile:u(20),run:u(2000+i as u128),kind:RunKind::Initial,
                        space:TextSpace{edition:u(4000+i as u128),resource_hash:[7;32],byte_len:100}}};
                let position=Operation{scope,id:id(10,seq+3),schema:OP_SCHEMA,delivery:BTreeMap::new(),
                    event:Event::PositionRecorded{run_start:run.id,session:u(21),byte_offset:50,kind:PositionKind::Active,supersedes:None}};
                for op in [create(scope,seq,fields()),create(scope,seq+1,fields()),run.into(),position.into()]{
                    put(&mut lib,op)?;
                }
            }
            (4096,4096,0,Some(id(10,3)))
        }
        "revision-graph"=>{
            // Same near-ceiling pending graph as the existing density mode,
            // without index allocation or its high-water memory in this run.
            for seq in 1..=1008{
                put(&mut lib,cat(scope,id(10,seq),CatalogEvent::Patch{entity:work(1),generation:id(90,1),
                    fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,
                        observed:(100..164).map(|n|id(n,1)).collect()})])}))?;
            }
            for seq in 1..=1207{
                put(&mut lib,Operation{scope,id:id(20,seq),schema:OP_SCHEMA,
                    delivery:(300..332).map(|n|(u(n),1)).collect(),
                    event:Event::ResumeChosen{run_start:id(99,1),policy:RESUME_POLICY,selected:id(100,1),
                        candidates:(100..164).map(|n|id(n,1)).collect(),
                        supersedes_choices:(200..264).map(|n|id(n,1)).collect()}}.into())?;
            }
            (2215,0,2215,None)
        }
        "revision-long"=>{
            // Full retained count concentrated in one run with an explicit
            // supersession chain; every historical position remains evidence.
            put(&mut lib,Operation{scope,id:id(10,1),schema:OP_SCHEMA,delivery:BTreeMap::new(),
                event:Event::RunStarted{profile:u(20),run:u(21),kind:RunKind::Initial,
                    space:TextSpace{edition:u(22),resource_hash:[7;32],byte_len:4096}}}.into())?;
            for seq in 2..=4096{
                put(&mut lib,Operation{scope,id:id(10,seq),schema:OP_SCHEMA,delivery:BTreeMap::new(),
                    event:Event::PositionRecorded{run_start:id(10,1),session:u(23),byte_offset:seq-1,
                        kind:PositionKind::Active,supersedes:(seq>2).then(||id(10,seq-1))}}.into())?;
            }
            (4096,4096,0,Some(id(10,1)))
        }
        _=>unreachable!("revision mode checked by main"),
    };
    flush(&mut lib,scope,&mut batch)?;metric("revision_ingest",start);
    println!("AUDIT_REVISION fixture={mode} records={records} encoded_bytes={encoded} accepted={accepted} pending={pending}");
    drop(lib);rss("revision_after_ingest");
    let lib=Library::open(&live)?;
    // Both isolated verification modes start with the same one-shot
    // build, then reopen. Report HWM inherited from build and the HWM
    // after either check-only or retained-session verification.
    if mode=="revision-values-check" || mode=="revision-values-verify"{
        let size=lib.rebuild_projection_revision(scope)?;
        assert_eq!(size,98529);
        drop(lib);
        let lib=Library::open(&live)?;
        rss("revision_isolated_before_check");
        let t=Instant::now();
        if mode=="revision-values-check"{
            assert_eq!(lib.check_projection_revision(scope)?,size);
            metric("revision_isolated_check",t);
            rss("revision_isolated_after_check");
        }else{
            let checked=lib.verify_projection_revision(scope)?;
            metric("revision_isolated_verify",t);
            rss("revision_isolated_after_check");
            assert!(checked.state().is_complete());
            assert_eq!(checked.state().accepted().len(),4096);
        }
        assert_eq!(fs::metadata(&path)?.len(),size);
        return Ok(());
    }
    // Isolate peak measurement before running any overlapping parity or
    // extra reference. Separate processes use identical density fixtures.
    // The session-only comparison excludes publication I/O; it is not an
    // old-vs-new end-to-end wall-clock benchmark.
    if mode=="revision-values-build" || mode=="revision-values-session"{
        rss("revision_isolated_before");
        let t=Instant::now();
        if mode=="revision-values-build"{
            let size=lib.rebuild_projection_revision(scope)?;
            metric("revision_isolated_durable_build",t);
            assert_eq!(size,98529);
            rss("revision_isolated_after");
            assert_eq!(fs::metadata(&path)?.len(),size);
            let verified=lib.verify_projection_revision(scope)?;
            assert_eq!(verified.state().accepted().len(),4096);
            assert!(verified.state().is_complete());
        }else{
            let shadow=lib.begin_shadow_replay(scope)?;
            let revision=shadow.projection_revision()?;
            metric("revision_isolated_session_encode",t);
            assert_eq!(revision.len(),98529);
            rss("revision_isolated_after");
            assert_eq!(shadow.state().accepted().len(),4096);
        }
        return Ok(());
    }
    let t=Instant::now();let reference=lib.mixed_replay(scope)?;metric("revision_reference_replay",t);
    assert_eq!(reference.accepted().len(),accepted);assert_eq!(reference.pending().len(),pending);
    assert_eq!(reference.is_complete(),pending==0);
    let history=run_key.map(|key|reference.history(key)).transpose()?;
    if mode=="revision-long"{
        assert_eq!(history.as_ref().unwrap().recommendation,Recommendation::Auto{
            candidate:id(10,4096),byte_offset:4095,reason:ResumeReason::SingleActive});
    }
    drop(reference);rss("revision_reference_replay");
    let t=Instant::now();let shadow=lib.begin_shadow_replay(scope)?;metric("revision_shadow_bootstrap",t);
    assert_eq!(shadow.state().accepted().len(),accepted);
    let t=Instant::now();let revision=shadow.projection_revision()?;metric("revision_encode",t);
    let size=revision.len() as u64;assert!(size>0&&size<=64*1024*1024);
    let checksum=Sha256::digest(&revision);
    drop(revision);drop(shadow);rss("revision_encode");
    let before=revision_disk(&live)?;
    let t=Instant::now();assert_eq!(lib.rebuild_projection_revision(scope)?,size);metric("revision_first_build",t);
    let after=revision_disk(&live)?;
    let data=fs::read(&path)?;assert_eq!(Sha256::digest(&data),checksum);drop(data);
    use std::os::unix::fs::MetadataExt;
    let file=fs::metadata(&path)?;
    assert_eq!(file.len(),size);
    println!("AUDIT_REVISION_DISK fixture={mode} revision_bytes={size} allocated_bytes={} root_before_logical={} root_after_logical={} root_before_allocated={} root_after_allocated={}",
        file.blocks()*512,before.0,after.0,before.1,after.1);
    rss("revision_first_build");drop(lib);
    let t=Instant::now();let lib=Library::open(&live)?;metric("revision_reopen_library",t);
    let t=Instant::now();let checked=lib.verify_projection_revision(scope)?;metric("revision_reopen_verify",t);
    assert_eq!(checked.state().accepted().len(),accepted);assert_eq!(checked.state().pending().len(),pending);
    if let Some(key)=run_key{assert_eq!(checked.history(key)?,*history.as_ref().unwrap());}
    assert_eq!(checked.state(),&lib.mixed_replay(scope)?);
    drop(checked);rss("revision_reopen_verify_and_parity");
    let mut reads=Vec::new();let mut builds=Vec::new();let mut checks=Vec::new();
    for _ in 0..5{
        let t=Instant::now();assert_eq!(lib.check_projection_revision(scope)?,size);checks.push(t.elapsed());
        let t=Instant::now();let checked=lib.verify_projection_revision(scope)?;reads.push(t.elapsed());
        assert_eq!(checked.state().accepted().len(),accepted);drop(checked);
        let t=Instant::now();assert_eq!(lib.rebuild_projection_revision(scope)?,size);builds.push(t.elapsed());
    }
    distribution("revision_warm_check",checks);distribution("revision_warm_verify",reads);distribution("revision_warm_rebuild",builds);
    assert_eq!(Sha256::digest(fs::read(&path)?),checksum);
    assert!(!fs::read_dir(&live)?.any(|entry|entry.is_ok_and(|e|e.file_name().to_string_lossy().starts_with(".projection-revision-build-"))));
    if let Some(key)=run_key{
        let checked=lib.verify_projection_revision(scope)?;
        let mut samples=Vec::new();for _ in 0..20{
            let t=Instant::now();let view=checked.history(key)?;samples.push(t.elapsed());
            assert_eq!(view,*history.as_ref().unwrap());
        }
        distribution("revision_run_projection",samples);
    }
    rss("revision_final");Ok(())
}

fn main()->Result{
    let dir=tempdir()?;let mode=std::env::args().nth(1).unwrap_or_else(||"dense".into());
    println!("AUDIT_ENV mode={mode} os={} arch={} sqlite={}",std::env::consts::OS,std::env::consts::ARCH,rusqlite::version());
    match mode.as_str(){"dense"=>dense(dir.path())?,"prefix"=>prefix(dir.path())?,"graph"=>graph(dir.path())?,
        "aggregate"=>aggregate(dir.path())?,"shadow"=>shadow(dir.path())?,"shadow-batch"=>shadow_batch(dir.path())?,
        "revision-values"|"revision-graph"|"revision-long"|"revision-values-build"|"revision-values-session"|"revision-values-check"|"revision-values-verify"=>revision_audit(dir.path(),&mode)?,
        _=>panic!("expected dense, prefix, graph, aggregate, shadow, shadow-batch or revision-values/graph/long/values-build/values-session/values-check/values-verify")}
    println!("AUDIT_RESULT {mode} ok");Ok(())
}
