use homelibrary_core::Library;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use tempfile::tempdir;
use uuid::Uuid;

fn intent(root: &Path, data: &[u8]) -> (String,String) {
    let stage = Uuid::new_v4().to_string();
    let hash = format!("{:x}", Sha256::digest(data));
    let db = Connection::open(root.join("library.db")).unwrap();
    db.execute("INSERT INTO import_job(id,hash,bytes,state,title,stage_id) VALUES (?1,?2,?3,'pending','Recovered',?4)",
        params![Uuid::new_v4().to_string(),hash,data.len() as i64,stage]).unwrap();
    (stage,hash)
}

#[test]
fn missing_stage_stays_interrupted_and_can_retry() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    drop(Library::open(root).unwrap());
    let (stage,_) = intent(root,b"chapter 3");
    let lib = Library::open(root).unwrap();
    assert!(lib.list().unwrap().is_empty());
    assert_eq!(lib.import_status().unwrap()[0].state,"interrupted");
    assert!(lib.import_status().unwrap()[0].error.is_some());
    drop(lib);
    fs::write(root.join("staging").join(format!("{stage}.part")),b"chapter 3").unwrap();
    let lib = Library::open(root).unwrap();
    assert_eq!(lib.list().unwrap().len(),1);
    assert_eq!(lib.import_status().unwrap()[0].state,"completed");
}

#[test]
fn corrupt_stage_is_not_published_or_removed() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    drop(Library::open(root).unwrap());
    let (stage,hash) = intent(root,b"chapter 4");
    let path = root.join("staging").join(format!("{stage}.part"));
    fs::write(&path,b"corrupted").unwrap();
    let lib = Library::open(root).unwrap();
    assert!(lib.list().unwrap().is_empty());
    assert_eq!(lib.import_status().unwrap()[0].state,"interrupted");
    assert!(!root.join("objects").join(hash).exists());
    assert_eq!(fs::read(path).unwrap(),b"corrupted");
}

#[test]
fn upgrade_v1_preserves_identity_and_checkpoint() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let sql = include_str!("../migrations/001_initial.sql");
    let db = Connection::open(root.join("library.db")).unwrap();
    db.execute_batch(sql).unwrap();
    db.execute("INSERT INTO migration VALUES (1,?1)",[format!("{:x}",Sha256::digest(sql.as_bytes()))]).unwrap();
    db.execute("INSERT INTO identity VALUES (1,'lib','profile','origin')",[]).unwrap();
    let hash = format!("{:x}", Sha256::digest(b"hello"));
    fs::create_dir(root.join("objects")).unwrap();
    fs::write(root.join("objects").join(&hash), b"hello").unwrap();
    db.execute("INSERT INTO asset VALUES (?1,5)",[&hash]).unwrap();
    db.execute("INSERT INTO work VALUES ('w','book')",[]).unwrap();
    db.execute("INSERT INTO edition VALUES ('e','w',?1,'txt')",[&hash]).unwrap();
    db.execute("INSERT INTO checkpoint VALUES ('e',3,2)",[]).unwrap();
    db.execute("INSERT INTO import_job VALUES ('old',?1,5,'pending')",["b".repeat(64)]).unwrap();
    db.pragma_update(None,"user_version",1).unwrap();
    drop(db);
    let lib = Library::open(root).unwrap();
    assert_eq!(lib.identity().unwrap().library_id,"lib");
    assert_eq!(lib.resume("e").unwrap().byte_offset,3);
    assert_eq!(lib.resume("e").unwrap().revision,2);
    assert_eq!(lib.import_status().unwrap()[0].state,"interrupted");
    drop(lib);
    let db = Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),if cfg!(feature="long-lived-journal"){14}else{13});
    drop(db);
    let snapshots: Vec<_> = fs::read_dir(root.join(".migration-backups")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(Library::verify_backup(snapshot).unwrap().books, 1);
    let old = Connection::open_with_flags(snapshot.join("library.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(old.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(old.query_row("SELECT revision FROM checkpoint",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    drop(old);
    let restored = root.join("restored");
    Library::restore_backup(snapshot,&restored).unwrap();
    let copy = Library::open(&restored).unwrap();
    assert_eq!(copy.read_text("e").unwrap(),"hello");
    assert_eq!(copy.resume("e").unwrap().revision,2);
    assert_ne!(copy.identity().unwrap().library_id,"lib");
    drop(copy);
    drop(Library::open(root).unwrap());
    assert_eq!(fs::read_dir(root.join(".migration-backups")).unwrap().count(),1);
}

fn empty_v1(root: &Path) {
    let sql = include_str!("../migrations/001_initial.sql");
    let db = Connection::open(root.join("library.db")).unwrap();
    db.execute_batch(sql).unwrap();
    db.execute("INSERT INTO migration VALUES (1,?1)",[format!("{:x}",Sha256::digest(sql.as_bytes()))]).unwrap();
    db.execute("INSERT INTO identity VALUES (1,'lib','profile','origin')",[]).unwrap();
    db.pragma_update(None,"user_version",1).unwrap();
}

#[test]
fn unavailable_backup_directory_blocks_migration() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    empty_v1(root);
    fs::write(root.join(".migration-backups"), b"keep me").unwrap();
    assert!(Library::open(root).is_err());
    let db = Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(db.query_row("SELECT count(*) FROM migration",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(fs::read(root.join(".migration-backups")).unwrap(),b"keep me");
}

#[test]
fn missing_asset_blocks_migration_without_losing_catalog() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    empty_v1(root);
    let db = Connection::open(root.join("library.db")).unwrap();
    db.execute("INSERT INTO asset VALUES (?1,5)",["a".repeat(64)]).unwrap();
    db.execute("INSERT INTO work VALUES ('w','book')",[]).unwrap();
    db.execute("INSERT INTO edition VALUES ('e','w',?1,'txt')",["a".repeat(64)]).unwrap();
    drop(db);
    assert!(Library::open(root).is_err());
    let db = Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(db.query_row("SELECT count(*) FROM edition",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    let snapshot = fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    assert!(!snapshot.join("manifest.tsv").exists());
    assert!(Library::verify_backup(snapshot).is_err());
}

#[test]
fn fresh_database_does_not_need_migration_backup() {
    let dir = tempdir().unwrap();
    let lib = Library::open(dir.path()).unwrap();
    assert!(!dir.path().join(".migration-backups").exists());
    assert!(lib.list().unwrap().is_empty());
}


#[test]
fn upgrade_v3_preserves_durable_receipts_and_old_snapshot() {
    use homelibrary_core::DurableJobState;
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    fs::create_dir(&root).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    for (i,sql) in [
        include_str!("../migrations/001_initial.sql"),
        include_str!("../migrations/002_import_recovery.sql"),
        include_str!("../migrations/003_durable_jobs.sql"),
    ].into_iter().enumerate() {
        db.execute_batch(sql).unwrap();
        db.execute("INSERT INTO migration VALUES (?1,?2)",
            params![i as i64+1,format!("{:x}",Sha256::digest(sql.as_bytes()))]).unwrap();
    }
    db.execute("INSERT INTO identity VALUES (1,'lib','profile','origin')",[]).unwrap();
    let id=Uuid::new_v4().to_string();
    db.execute("INSERT INTO durable_job(id,kind,title) VALUES (?1,'import_txt','Waiting')",[&id]).unwrap();
    db.pragma_update(None,"user_version",3).unwrap();
    drop(db);
    let lib=Library::open(&root).unwrap();
    assert_eq!(lib.identity().unwrap().library_id,"lib");
    assert_eq!(lib.durable_job(&id).unwrap().state,DurableJobState::AwaitingSource);
    drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),if cfg!(feature="long-lived-journal"){14}else{13});
    let cursor:Option<String>=db.query_row("SELECT last_import_id FROM recovery_cursor",[],|r|r.get(0)).unwrap();
    assert_eq!(cursor,None);
    drop(db);
    let snapshot=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(Library::verify_backup(&snapshot).unwrap().unfinished_imports,1);
    let old=Connection::open_with_flags(snapshot.join("library.db"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(old.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),3);
    drop(old);
    let restored=dir.path().join("restored");
    Library::restore_backup(&snapshot,&restored).unwrap();
    let copy=Library::open(restored).unwrap();
    assert_eq!(copy.durable_job(&id).unwrap().state,DurableJobState::AwaitingSource);
    assert_ne!(copy.identity().unwrap().library_id,"lib");
}
