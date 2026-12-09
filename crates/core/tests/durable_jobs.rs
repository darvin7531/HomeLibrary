use homelibrary_core::{DurableJobState as State, Error, Library, Runtime, RuntimeConfig};
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

#[test]
fn durable_enqueue_survives_restart_and_executes_once() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let source=dir.path().join("source.txt");
    fs::write(&source,"hello").unwrap();
    let id=Uuid::new_v4().to_string();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    let h=rt.handle();
    let receipt=h.enqueue_import(&id,"Named book").unwrap().wait().unwrap();
    assert_eq!(receipt.state,State::AwaitingSource);
    assert_eq!(h.enqueue_import(&id,"Named book").unwrap().wait().unwrap(),receipt);
    assert!(matches!(h.enqueue_import(&id,"other").unwrap().wait(),Err(Error::Invalid(_))));
    assert!(h.import_status().unwrap().wait().unwrap().is_empty());
    rt.shutdown().unwrap();

    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    let h=rt.handle();
    assert_eq!(h.durable_job(&id).unwrap().wait().unwrap(),receipt);
    assert!(h.execute_queued_import(&id,dir.path().join("missing.txt")).unwrap().wait().is_err());
    assert_eq!(h.durable_job(&id).unwrap().wait().unwrap().state,State::AwaitingSource);
    let book=h.execute_queued_import(&id,&source).unwrap().wait().unwrap();
    assert_eq!(book.title,"Named book");
    let result=h.durable_job(&id).unwrap().wait().unwrap();
    assert_eq!(result.state,State::Completed);
    assert_eq!(result.edition_id,Some(book.edition_id));
    assert!(h.execute_queued_import(&id,&source).unwrap().wait().is_err());
    assert!(h.cancel_queued_import(&id).unwrap().wait().is_err());
    assert_eq!(h.import_status().unwrap().wait().unwrap().len(),1);
    rt.shutdown().unwrap();
    assert_eq!(Library::open(root).unwrap().durable_job(&id).unwrap(),result);
}

#[test]
fn cancellation_and_pagination_preserve_receipts() {
    let dir=tempdir().unwrap();
    let mut lib=Library::open(dir.path()).unwrap();
    let ids:Vec<_>=(0..4).map(|_|Uuid::new_v4().to_string()).collect();
    for id in &ids { lib.enqueue_import(id,"book").unwrap(); }
    assert!(lib.enqueue_import("not a uuid","book").is_err());
    assert!(lib.enqueue_import(&ids[0]," ").is_err());
    let cancelled=lib.cancel_queued_import(&ids[0]).unwrap();
    assert_eq!(cancelled.state,State::Cancelled);
    assert_eq!(lib.cancel_queued_import(&ids[0]).unwrap(),cancelled);
    assert_eq!(lib.enqueue_import(&ids[0],"book").unwrap(),cancelled);
    assert!(lib.execute_queued_import(&ids[0],dir.path().join("book.txt")).is_err());
    let first=lib.durable_jobs("",2).unwrap();
    let second=lib.durable_jobs(&first.next_after.unwrap(),2).unwrap();
    assert_eq!(second.next_after,None);
    let mut got:Vec<_>=first.jobs.into_iter().chain(second.jobs).map(|j|j.id).collect();
    let mut want=ids; got.sort();want.sort();assert_eq!(got,want);
    assert!(lib.durable_jobs("",65).is_err());
}

#[test]
fn backup_preserves_unbound_job_without_replaying_source() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let snap=dir.path().join("snapshot");
    let restored=dir.path().join("restored");
    let id=Uuid::new_v4().to_string();
    let lib=Library::open(&root).unwrap();
    let job=lib.enqueue_import(&id,"book").unwrap();
    let report=lib.backup(&snap).unwrap();
    assert_eq!(report.unfinished_imports,1);
    Library::restore_backup(&snap,&restored).unwrap();
    let copy=Library::open(restored).unwrap();
    assert_eq!(copy.durable_job(&id).unwrap(),job);
    assert!(copy.list().unwrap().is_empty());
    assert!(copy.import_status().unwrap().is_empty());
    assert_ne!(copy.identity().unwrap(),lib.identity().unwrap());
}

#[test]
fn staged_durable_job_recovers_without_original() {
    use rusqlite::{Connection,params};
    use sha2::{Digest,Sha256};
    let dir=tempdir().unwrap();
    let root=dir.path();
    let id=Uuid::new_v4().to_string();
    let stage=Uuid::new_v4().to_string();
    let lib=Library::open(root).unwrap();
    lib.enqueue_import(&id,"Recovered").unwrap();
    drop(lib);
    let data=b"durable";
    fs::write(root.join("staging").join(format!("{stage}.part")),data).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute("INSERT INTO import_job(id,hash,bytes,state,title,stage_id) VALUES (?1,?2,?3,'pending','Recovered',?4)",
        params![id,format!("{:x}",Sha256::digest(data)),data.len() as i64,stage]).unwrap();
    drop(db);
    let lib=Library::open(root).unwrap();
    let result=lib.durable_job(&id).unwrap();
    assert_eq!(result.state,State::Completed);
    assert_eq!(lib.read_text(&result.edition_id.unwrap()).unwrap(),"durable");
    assert_eq!(lib.import_status().unwrap().len(),1);
}
