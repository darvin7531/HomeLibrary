use homelibrary_core::{Library,activity::{ActivitySample,DocumentSpace},history::Interval};
use uuid::Uuid;
#[test]
fn explicit_txt_repeat_and_reopen_preserve_history(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Book.txt");std::fs::write(&p,b"abcdef").unwrap();
 let b=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&b.edition_id).unwrap();
 let old=lib.start_txt_activity(id,0,0).unwrap();
 let old=lib.record_txt_activity(old.id,ActivitySample{expected_revision:0,active_ms:5000,spans:vec![Interval{start:0,end:3}]}).unwrap();
 let cp=lib.save_checkpoint(&b.edition_id,3,0).unwrap();
 assert!(lib.start_txt_pass(id,3,cp.revision,true).is_err());
 let cp=lib.save_checkpoint(&b.edition_id,0,cp.revision).unwrap();
 let repeat=lib.start_txt_pass(id,0,cp.revision,true).unwrap();
 assert!(lib.record_txt_activity(old.id,ActivitySample{expected_revision:1,active_ms:1000,spans:vec![]}).is_err());
 let cp=lib.save_checkpoint(&b.edition_id,2,cp.revision).unwrap();
 drop(lib);let mut lib=Library::open(&root).unwrap();
 let resumed=lib.start_txt_activity(id,2,cp.revision).unwrap();
 let cp=lib.save_checkpoint(&b.edition_id,0,cp.revision).unwrap();
 let second=lib.start_txt_pass(id,0,cp.revision,true).unwrap();
 let page=lib.txt_activity_page(None,32).unwrap();
 for (session,n) in [(old,0),(repeat,1),(resumed,1),(second,2)]{assert!(page.entries.iter().any(|e|e.session==session&&e.pass_no==n));}
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 let restored_cp=copy.resume(&b.edition_id).unwrap();
 let next=copy.start_txt_activity(id,0,restored_cp.revision).unwrap();
 assert!(copy.txt_activity_page(None,32).unwrap().entries.iter().any(|e|e.session==next&&e.pass_no==2));
}
#[test]
fn document_repeat_is_independent_and_requires_beginning(){
 let dir=tempfile::tempdir().unwrap();let mut lib=Library::open(dir.path().join("live")).unwrap();
 let p=dir.path().join("Book.pdf");std::fs::write(&p,b"opaque fixture").unwrap();let b=lib.import_local_media(&p).unwrap();
 let space=DocumentSpace::Pdf{pages:4};
 let old=lib.start_document_activity(b.id,b.hash,space,0,0).unwrap();
 let repeat=lib.start_document_pass(b.id,b.hash,space,0,0,true).unwrap();
 let reopened=lib.start_document_activity(b.id,b.hash,space,0,0).unwrap();
 let page=lib.document_activity_page(None,32).unwrap();
 for (activity,n) in [(old,0),(repeat,1),(reopened,1)]{assert!(page.entries.iter().any(|e|e.activity==activity&&e.pass_no==n));}
 assert!(lib.start_document_pass(b.id,b.hash,space,1,0,true).is_err());
}

#[test]
fn legacy_v13_snapshot_keeps_sessions_and_txt_enrollment_guard(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Book.txt");std::fs::write(&p,b"abcdef").unwrap();
 let b=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&b.edition_id).unwrap();
 let old=lib.start_txt_activity(id,0,0).unwrap();
 drop(lib);
 let db=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 db.execute_batch("DROP TABLE reading_pass_session; PRAGMA user_version=13;").unwrap();drop(db);
 let lib=Library::open(&root).unwrap();
 let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 let entries=copy.txt_activity_page(None,32).unwrap().entries;
 assert_eq!(entries.len(),1);assert_eq!(entries[0].session,old);assert_eq!(entries[0].pass_no,0);
 let cp=copy.resume(&b.edition_id).unwrap();
 let repeat=copy.start_txt_pass(id,0,cp.revision,true).unwrap();
 let p=dir.path().join("Other.txt");std::fs::write(&p,b"other book").unwrap();
 let other=copy.import_txt(p).unwrap();let other_id=Uuid::parse_str(&other.edition_id).unwrap();
 let independent=copy.start_txt_activity(other_id,0,0).unwrap();
 let entries=copy.txt_activity_page(None,32).unwrap().entries;
 assert!(entries.iter().any(|e|e.session==independent&&e.pass_no==0));
 assert!(entries.iter().any(|e|e.session==repeat&&e.pass_no==1));
 std::fs::write(restored.join(".enrollment-initialized"),b"guard fixture").unwrap();
 copy.backup(dir.path().join("txt-only")).unwrap();
 let db=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 db.execute("UPDATE reading_pass_session SET edition=?1",[other_id.as_bytes().as_slice()]).unwrap();drop(db);
 assert!(copy.txt_activity_page(None,32).is_err());
 assert!(copy.backup(dir.path().join("bad")).is_err());
}
