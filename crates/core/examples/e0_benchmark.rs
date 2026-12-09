//! Reproducible local E0 workload, not a production SLA.
use homelibrary_core::{JobState, Library, Runtime, RuntimeConfig};
use std::{fs, path::Path, time::{Duration, Instant}};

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

// Inspect the exact page SQL shape after the runtime has released the root.
// Read-only connection; no database mutation, query plan is diagnostic.
fn catalog_plan(root:&Path) {
    let db=rusqlite::Connection::open_with_flags(root.join("library.db"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let select="SELECT e.id,w.title,a.hash,a.bytes FROM work w CROSS JOIN edition e ON e.work_id=w.id CROSS JOIN asset a ON a.hash=e.asset_hash";
    for (name,condition) in [("first",""),("after","WHERE w.title>=?1 AND (w.title,e.id) > (?1,?2)")] {
        let sql=format!("EXPLAIN QUERY PLAN {select} {condition} ORDER BY w.title,e.id LIMIT 65");
        let mut stmt=db.prepare(&sql).unwrap();
        let rows=if name=="first" {
            stmt.query_map([],|r|r.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
        } else {
            stmt.query_map(["book-00000100",""],|r|r.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        for detail in rows { println!("E0_PLAN {name}: {detail}"); }
    }
}

fn main() {
    // Fixed profiles avoid arbitrary unbounded input. Heavy requires ~7 GiB
    // of temporary storage, plus filesystem and SQLite overhead.
    let mut args=std::env::args().skip(1);
    let (profile,books,small)=match args.next().as_deref() {
        None|Some("baseline") => ("baseline",1000usize,64*1024usize),
        Some("heavy") => ("heavy",10_000usize,212*1024usize),
        _ => panic!("expected baseline or heavy"),
    };
    assert!(args.next().is_none(),"unexpected arguments");
    println!("E0_ENV profile={profile} os={} arch={} sqlite={} cpus={:?} books={books} small_bytes={small} large_bytes={LARGE} samples={SAMPLES}",
        std::env::consts::OS,std::env::consts::ARCH,rusqlite::version(),std::thread::available_parallelism().map(|n|n.get()));
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path().join("live");
    let sources=dir.path().join("sources");
    fs::create_dir(&sources).unwrap();
    let snap=dir.path().join("snapshot");
    let restored=dir.path().join("restored");
    let payload=(books-1)*small+LARGE;
    let available=fs2::available_space(dir.path()).unwrap();
    println!("E0_ENV logical_book_bytes={payload} initial_free_bytes={available}");
    let required=3*payload as u64+512*1024*1024;
    assert!(available>=required,"insufficient temporary disk space for workload: require {required} bytes");

    rss("initial");

    let start=Instant::now();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    elapsed("fresh_start",start);
    let h=rt.handle();
    let start=Instant::now();
    let mut imports=Vec::with_capacity(books);
    let mut large=None;
    for i in 0..books {
        // Vary titles, with deliberate duplicate-title groups.
        let source=sources.join(format!("book-{:08}.txt",i/4));
        fixture(&source,i,if i==books-1 {LARGE} else {small});
        let t=Instant::now();
        let book=h.import_txt(&source).unwrap().wait().unwrap();
        imports.push(t.elapsed());
        if i==books-1 { large=Some((book,source)); }
        else { fs::remove_file(source).unwrap(); }
    }
    elapsed("fixture_and_import_total",start);
    distribution("import",imports);
    let (large,source)=large.unwrap();
    let t=Instant::now();
    let duplicate=h.import_txt(&source).unwrap().wait().unwrap();
    elapsed("duplicate_large_import",t);
    assert_eq!(large,duplicate);
    let list=h.list().unwrap().wait().unwrap();
    assert_eq!(list.len(),books);
    assert_eq!(list.iter().map(|b|b.bytes as usize).sum::<usize>(),payload);
    // Validate the entire live traversal against the existing full list.
    let t=Instant::now();
    let mut cursor=None;
    let mut page_cursors=Vec::new();
    let mut seen=0;
    loop {
        page_cursors.push(cursor.clone());
        let page=h.list_page(cursor,64).unwrap().wait().unwrap();
        assert_eq!(page.books,list[seen..seen+page.books.len()]);
        seen+=page.books.len();
        cursor=page.next_after;
        if cursor.is_none() { break; }
    }
    assert_eq!(seen,books);
    elapsed("page_walk_64",t);
    drop(list);
    rss("after_import");

    let mut lists=Vec::new();
    for _ in 0..SAMPLES {
        let t=Instant::now();
        assert_eq!(h.list().unwrap().wait().unwrap().len(),books);
        lists.push(t.elapsed());
    }
    distribution("list_all",lists);
    for (name,idx) in [("page_first_64",0),("page_middle_64",page_cursors.len()/2),("page_last_64",page_cursors.len()-1)] {
        let mut samples=Vec::new();
        for _ in 0..SAMPLES {
            let t=Instant::now();
            let page=h.list_page(page_cursors[idx].clone(),64).unwrap().wait().unwrap();
            assert!(!page.books.is_empty() && page.books.len()<=64);
            samples.push(t.elapsed());
        }
        distribution(name,samples);
    }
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
    elapsed("verify_all",t);
    assert_eq!(verify.len(),books);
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
    assert_eq!(report.books,books);
    println!("E0_ENV snapshot_logical_bytes={}",report.bytes);
    rss("after_backup");
    rt.shutdown().unwrap();
    catalog_plan(&root);

    let t=Instant::now();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    elapsed("reopen",t);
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
    assert_eq!(lib.list().unwrap().len(),books);
    let restored_cp=lib.resume(&large.edition_id).unwrap();
    assert!(history.contains(&restored_cp));
    assert!(lib.verify().unwrap().iter().all(|v|v.valid));
    assert_ne!(lib.identity().unwrap(),Library::open(&root).unwrap().identity().unwrap());
    println!("E0_ENV snapshot_checkpoint_revision={} final_live_revision={}",restored_cp.revision,cp.revision);
    rss("end");
    println!("E0_RESULT ok");
}
