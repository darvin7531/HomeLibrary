use homelibrary_core::{Error, Library, Runtime, RuntimeConfig, STARTUP_RECOVERY_LIMIT};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use tempfile::tempdir;
use uuid::Uuid;

fn pending(root: &Path, id: &str, data: &[u8], present: bool) -> String {
    let stage = Uuid::new_v4().to_string();
    let hash = format!("{:x}", Sha256::digest(data));
    if present { fs::write(root.join("staging").join(format!("{stage}.part")),data).unwrap(); }
    let db = Connection::open(root.join("library.db")).unwrap();
    db.execute("INSERT INTO import_job(id,hash,bytes,state,title,stage_id) VALUES (?1,?2,?3,'pending',?1,?4)",
        params![id,hash,data.len() as i64,stage]).unwrap();
    stage
}

#[test]
fn startup_caps_attempts_and_cursor_skips_failures() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    drop(Library::open(root).unwrap());
    for i in 0..STARTUP_RECOVERY_LIMIT { pending(root,&format!("missing-{i}"),b"missing",false); }
    pending(root,"later-1",b"chapter one",true);
    pending(root,"later-2",b"chapter two",true);
    let mut lib = Library::open(root).unwrap();
    let report = lib.startup_recovery();
    assert_eq!(report.attempted,STARTUP_RECOVERY_LIMIT);
    assert_eq!(report.interrupted,STARTUP_RECOVERY_LIMIT);
    assert_eq!(report.completed,0);
    assert!(lib.list().unwrap().is_empty());
    let page = lib.recovery_page(report.next_after.unwrap(),1).unwrap();
    assert_eq!(page.job_ids,vec!["later-1"]);
    lib.retry_import(&page.job_ids[0]).unwrap();
    let page = lib.recovery_page(page.next_after.unwrap(),1).unwrap();
    assert_eq!(page.job_ids,vec!["later-2"]);
    assert_eq!(page.next_after,None);
    lib.retry_import(&page.job_ids[0]).unwrap();
    assert_eq!(lib.list().unwrap().len(),2);
    assert_eq!(lib.import_status().unwrap().len(),STARTUP_RECOVERY_LIMIT+2);
    assert!(matches!(lib.retry_import("later-2"),Err(Error::NotFound(_))));
    assert!(lib.recovery_page(0,0).is_err());
    assert!(lib.recovery_page(0,65).is_err());
    assert!(lib.recovery_page(-1,1).is_err());
}

#[test]
fn retry_uses_same_durable_job_without_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    drop(Library::open(root).unwrap());
    let stage = pending(root,"recover-me",b"restored",false);
    let rt = Runtime::start(root,RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    assert_eq!(h.startup_recovery().unwrap().wait().unwrap().interrupted,1);
    assert!(h.retry_import("recover-me").unwrap().wait().is_err());
    fs::write(root.join("staging").join(format!("{stage}.part")),b"restored").unwrap();
    let book = h.retry_import("recover-me").unwrap().wait().unwrap();
    assert_eq!(h.read_text(&book.edition_id).unwrap().wait().unwrap(),"restored");
    let jobs = h.import_status().unwrap().wait().unwrap();
    assert_eq!(jobs.len(),1);
    assert_eq!(jobs[0].id,"recover-me");
    assert_eq!(jobs[0].state,"completed");
    assert_eq!(h.recovery_page(0,8).unwrap().wait().unwrap().job_ids.len(),0);
    rt.shutdown().unwrap();
    assert_eq!(Library::open(root).unwrap().list().unwrap().len(),1);
}

#[test]
fn unattempted_intents_survive_restart_and_backup() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    drop(Library::open(&root).unwrap());
    for i in 0..STARTUP_RECOVERY_LIMIT+2 {
        pending(&root,&format!("job-{i}"),format!("book {i}").as_bytes(),true);
    }
    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.startup_recovery().completed,STARTUP_RECOVERY_LIMIT);
    assert_eq!(lib.backup(&snapshot).unwrap().unfinished_imports,2);
    drop(lib);
    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.startup_recovery().completed,2);
    assert_eq!(lib.list().unwrap().len(),STARTUP_RECOVERY_LIMIT+2);
    Library::restore_backup(&snapshot,&restored).unwrap();
    let copy = Library::open(restored).unwrap();
    assert_eq!(copy.startup_recovery().completed,2);
    assert_eq!(copy.list().unwrap().len(),STARTUP_RECOVERY_LIMIT+2);
}

#[test]
fn repeated_startups_visit_later_jobs_then_wrap() {
    let dir=tempdir().unwrap();
    let root=dir.path();
    drop(Library::open(root).unwrap());
    let first=pending(root,"first",b"repair later",false);
    for i in 1..STARTUP_RECOVERY_LIMIT {
        pending(root,&format!("missing-{i}"),b"missing",false);
    }
    pending(root,"last",b"newer book",true);
    let lib=Library::open(root).unwrap();
    assert_eq!(lib.startup_recovery().interrupted,STARTUP_RECOVERY_LIMIT);
    drop(lib);
    let lib=Library::open(root).unwrap();
    assert_eq!(lib.startup_recovery().completed,1);
    assert_eq!(lib.startup_recovery().attempted,1);
    assert_eq!(lib.list().unwrap()[0].title,"last");
    drop(lib);
    fs::write(root.join("staging").join(format!("{first}.part")),b"repair later").unwrap();
    let lib=Library::open(root).unwrap();
    assert_eq!(lib.startup_recovery().completed,1);
    assert_eq!(lib.startup_recovery().attempted,STARTUP_RECOVERY_LIMIT);
    assert_eq!(lib.list().unwrap().len(),2);
}

#[test]
fn restored_root_starts_new_recovery_pass() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let snapshot=dir.path().join("snapshot");
    let restored=dir.path().join("restored");
    drop(Library::open(&root).unwrap());
    for i in 0..STARTUP_RECOVERY_LIMIT {
        pending(&root,&format!("missing-{i}"),b"missing",false);
    }
    pending(&root,"later",b"newer",true);
    let lib=Library::open(&root).unwrap();
    assert_eq!(lib.startup_recovery().interrupted,STARTUP_RECOVERY_LIMIT);
    assert_eq!(lib.backup(&snapshot).unwrap().unfinished_imports,STARTUP_RECOVERY_LIMIT+1);
    Library::restore_backup(&snapshot,&restored).unwrap();
    let copy=Library::open(&restored).unwrap();
    assert_eq!(copy.startup_recovery().interrupted,STARTUP_RECOVERY_LIMIT);
    drop(copy);
    let copy=Library::open(&restored).unwrap();
    assert_eq!(copy.startup_recovery().completed,1);
    assert_eq!(copy.list().unwrap()[0].title,"later");
    drop(copy);
    drop(lib);
    let live=Library::open(root).unwrap();
    assert_eq!(live.startup_recovery().completed,1);
}
