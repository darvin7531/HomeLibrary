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
    db.execute("INSERT INTO asset VALUES (?1,5)",["a".repeat(64)]).unwrap();
    db.execute("INSERT INTO work VALUES ('w','book')",[]).unwrap();
    db.execute("INSERT INTO edition VALUES ('e','w',?1,'txt')",["a".repeat(64)]).unwrap();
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
    assert_eq!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).unwrap(),2);
}
