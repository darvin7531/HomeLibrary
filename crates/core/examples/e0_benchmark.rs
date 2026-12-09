//! Reproducible local E0 workload, not a production SLA.
use homelibrary_core::{JobState, Library, Runtime, RuntimeConfig};
use std::{fs, path::Path, time::{Duration, Instant}};

const BOOKS: usize = 1000;
const SMALL: usize = 64 * 1024;
const LARGE: usize = 16 * 1024 * 1024;
const SAMPLES: usize = 100;

fn rss(stage: &str) {
    // Process-wide Linux high-water mark, includes the harness and retained results.
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines().filter(|l| l.starts_with("VmRSS:") || l.starts_with("VmHWM:")) {
            println!("E0_RSS stage={stage} {}",line.replace('\t'," "));
        }
    }
}

fn distribution(name:&str,mut samples:Vec<Duration>) {
    samples.sort_unstable();
    let n=samples.len();
    let percentile=|p:usize| samples[(n*p).div_ceil(100)-1].as_secs_f64()*1000.0;
    println!("E0_METRIC {name} n={n} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",
        percentile(50),percentile(95),percentile(100));
}

fn elapsed(name:&str,start:Instant) {
    println!("E0_METRIC {name} elapsed_ms={:.3}",start.elapsed().as_secs_f64()*1000.0);
}

fn fixture(path:&Path,index:usize,len:usize) {
    let mut bytes=vec![b'a';len];
    let header=format!("Book {index:08}\n");
    bytes[..header.len()].copy_from_slice(header.as_bytes());
    fs::write(path,bytes).unwrap();
}

fn main() {
    println!("E0_ENV os={} arch={} sqlite={} cpus={:?} books={BOOKS} small_bytes={SMALL} large_bytes={LARGE} samples={SAMPLES}",
        std::env::consts::OS,std::env::consts::ARCH,rusqlite::version(),std::thread::available_parallelism().map(|n|n.get()));
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path().join("live");
    let source=dir.path().join("source.txt");
    let snap=dir.path().join("snapshot");
    let restored=dir.path().join("restored");
    let payload=(BOOKS-1)*SMALL+LARGE;
    println!("E0_ENV logical_book_bytes={payload} initial_free_bytes={}",fs2::available_space(dir.path()).unwrap());
    rss("initial");

    let start=Instant::now();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    elapsed("fresh_start",start);
    let h=rt.handle();
    let start=Instant::now();
    let mut imports=Vec::with_capacity(BOOKS);
    let mut large=None;
    for i in 0..BOOKS {
        fixture(&source,i,if i==BOOKS-1 {LARGE} else {SMALL});
        let t=Instant::now();
        let book=h.import_txt(&source).unwrap().wait().unwrap();
        imports.push(t.elapsed());
        if i==BOOKS-1 { large=Some(book); }
    }
    elapsed("fixture_and_import_total",start);
    distribution("import",imports);
    let large=large.unwrap();
    let t=Instant::now();
    let duplicate=h.import_txt(&source).unwrap().wait().unwrap();
    elapsed("duplicate_large_import",t);
    assert_eq!(large,duplicate);
    let list=h.list().unwrap().wait().unwrap();
    assert_eq!(list.len(),BOOKS);
    assert_eq!(list.iter().map(|b|b.bytes as usize).sum::<usize>(),payload);
    drop(list);
    rss("after_import");

    let mut lists=Vec::new();
    for _ in 0..SAMPLES {
        let t=Instant::now();
        assert_eq!(h.list().unwrap().wait().unwrap().len(),BOOKS);
        lists.push(t.elapsed());
    }
    distribution("list_1000",lists);
    let t=Instant::now();
    let mut cp=h.save_checkpoint(&large.edition_id,1,0).unwrap().wait().unwrap();
    elapsed("cold_checkpoint_16mib",t);
    let mut warm=Vec::new();
    for i in 0..SAMPLES {
        let t=Instant::now();
        cp=h.save_checkpoint(&large.edition_id,i as i64+2,cp.revision).unwrap().wait().unwrap();
        warm.push(t.elapsed());
    }
    distribution("warm_checkpoint_16mib",warm);
    rss("after_checkpoint");

    let t=Instant::now();
    let verify=h.verify().unwrap().wait().unwrap();
    elapsed("verify_1000",t);
    assert_eq!(verify.len(),BOOKS);
    assert!(verify.iter().all(|v|v.valid));
    drop(verify);

    // Keep an exact earlier checkpoint: the backup may capture before or
    // after a submitted control write, but never a torn revision/offset.
    let before=cp.clone();
    let t=Instant::now();
    let backup=h.backup(&snap).unwrap();
    let mut history=vec![before];
    let mut concurrent=Vec::new();
    let mut running=Vec::new();
    for i in 0..SAMPLES {
        let was_running=backup.state()==JobState::Running;
        let t=Instant::now();
        cp=h.save_checkpoint(&large.edition_id,1000+i as i64,cp.revision).unwrap().wait().unwrap();
        let took=t.elapsed();
        concurrent.push(took);
        if was_running && backup.state()==JobState::Running { running.push(took); }
        history.push(cp.clone());
    }
    let report=backup.wait().unwrap();
    elapsed("backup_and_100_checkpoints",t);
    distribution("checkpoint_during_backup_submission_window",concurrent);
    println!("E0_ENV backup_running_at_both_checkpoint_boundaries={}",running.len());
    if !running.is_empty() { distribution("checkpoint_while_backup_ticket_running",running); }
    assert_eq!(report.books,BOOKS);
    println!("E0_ENV snapshot_logical_bytes={}",report.bytes);
    rss("after_backup");
    rt.shutdown().unwrap();

    let t=Instant::now();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    elapsed("reopen_1000",t);
    assert_eq!(rt.handle().resume(&large.edition_id).unwrap().wait().unwrap(),cp);
    rt.shutdown().unwrap();
    let t=Instant::now();
    assert_eq!(Library::verify_backup(&snap).unwrap(),report);
    elapsed("verify_snapshot",t);
    let t=Instant::now();
    Library::restore_backup(&snap,&restored).unwrap();
    elapsed("restore",t);
    let t=Instant::now();
    let lib=Library::open(&restored).unwrap();
    elapsed("open_restored",t);
    assert_eq!(lib.list().unwrap().len(),BOOKS);
    let restored_cp=lib.resume(&large.edition_id).unwrap();
    assert!(history.contains(&restored_cp));
    assert!(lib.verify().unwrap().iter().all(|v|v.valid));
    assert_ne!(lib.identity().unwrap(),Library::open(&root).unwrap().identity().unwrap());
    println!("E0_ENV snapshot_checkpoint_revision={} final_live_revision={}",restored_cp.revision,cp.revision);
    rss("end");
    println!("E0_RESULT ok");
}
