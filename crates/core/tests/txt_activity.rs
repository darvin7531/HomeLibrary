use homelibrary_core::{Library,activity::ActivitySample,history::Interval};
use uuid::Uuid;
fn sample(revision:u64,ms:u64,spans:Vec<Interval>)->ActivitySample{ActivitySample{expected_revision:revision,active_ms:ms,spans}}
#[test]
fn local_activity_opening_gaps_rewind_and_backup(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Book.txt");std::fs::write(&p,"aмир hello").unwrap();
 let b=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&b.edition_id).unwrap();
 let cp=lib.save_checkpoint(&b.edition_id,7,0).unwrap();
 let journal=lib.history_scopes().unwrap();
 let first=lib.start_txt_activity(id,7,cp.revision).unwrap();assert_eq!(first.covered_bytes(),0);assert_eq!(first.active_ms,0);
 assert!(lib.record_txt_activity(first.id,sample(0,1000,vec![Interval{start:1,end:2}])).is_err());
 let next=lib.record_txt_activity(first.id,sample(0,5000,vec![Interval{start:7,end:9},Interval{start:0,end:3}])).unwrap();
 assert_eq!(next.covered_bytes(),5);assert_eq!(next.active_ms,5000);
 assert!(lib.record_txt_activity(first.id,sample(0,1000,vec![])).is_err());
 let next=lib.record_txt_activity(first.id,sample(1,5000,vec![Interval{start:1,end:5}])).unwrap();
 assert_eq!(next.spans,vec![Interval{start:0,end:5},Interval{start:7,end:9}]);assert_eq!(next.covered_bytes(),7);
 let second=lib.start_txt_activity(id,7,cp.revision).unwrap();
 assert!(lib.record_txt_activity(first.id,sample(2,1000,vec![])).is_err());
 assert_eq!(lib.resume(&b.edition_id).unwrap(),cp);assert_eq!(lib.history_scopes().unwrap(),journal);
 let page=lib.txt_activity_page(None,1).unwrap();let tail=lib.txt_activity_page(page.next,1).unwrap();
 assert_eq!(page.entries.len()+tail.entries.len(),2);assert!(tail.next.is_none());
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();let page=copy.txt_activity_page(None,32).unwrap();
 assert!(page.entries.iter().any(|e|e.session==next));assert!(page.entries.iter().any(|e|e.session==second));
 assert!(copy.record_txt_activity(second.id,sample(0,1000,vec![])).is_err());
 drop(lib);let mut lib=Library::open(root).unwrap();assert!(lib.record_txt_activity(second.id,sample(0,1000,vec![])).is_err());
}
#[test]
fn txt_activity_with_enrollment_marker_preserves_portable_backup(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Book.txt");std::fs::write(&p,b"abc").unwrap();
 let b=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&b.edition_id).unwrap();
 std::fs::write(root.join(".enrollment-initialized"),b"guard fixture").unwrap();
 let s=lib.start_txt_activity(id,0,0).unwrap();
 lib.record_txt_activity(s.id,sample(0,3000,vec![Interval{start:0,end:1}])).unwrap();
 lib.backup(dir.path().join("backup")).unwrap();
 let db=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 db.execute("UPDATE txt_activity SET spans='0:99'",[]).unwrap();drop(db);
 assert!(lib.backup(dir.path().join("invalid")).is_err());
}

#[test]
fn legacy_v10_snapshot_migrates_activity_without_touching_collections(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Book.txt");std::fs::write(&p,b"abc").unwrap();
 let b=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&b.edition_id).unwrap();
 let collection=lib.create_collection("Old").unwrap();drop(lib);
 let db=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 db.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; DROP TABLE txt_activity; PRAGMA user_version=10;").unwrap();drop(db);
 let lib=Library::open(&root).unwrap();let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 assert!(copy.txt_activity_page(None,32).unwrap().entries.is_empty());
 assert_eq!(copy.collections().unwrap(),vec![collection.clone()]);
 copy.start_txt_activity(id,0,0).unwrap();
 assert_eq!(copy.collections().unwrap(),vec![collection]);
}
