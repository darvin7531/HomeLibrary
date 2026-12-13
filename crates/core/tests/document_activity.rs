use homelibrary_core::{Library,activity::{ActivitySample,DocumentSpace},history::Interval};
fn sample(revision:u64,start:u64,end:u64)->ActivitySample{ActivitySample{expected_revision:revision,active_ms:5000,spans:vec![Interval{start,end}]}}
#[test]
fn ebook_pdf_coordinates_and_portable_history(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Book.epub");std::fs::write(&p,b"opaque ebook fixture").unwrap();
 let ebook=lib.import_local_media(&p).unwrap();
 let space=DocumentSpace::Ebook{fingerprint:[9;32],text_len:100};
 assert!(lib.start_document_activity(ebook.id,[0;32],space,0,0).is_err());
 let a=lib.start_document_activity(ebook.id,ebook.hash,space,0,0).unwrap();
 assert_eq!(a.covered_units(),0);
 let a=lib.record_document_activity(a.session.id,sample(0,0,10)).unwrap();
 assert!(lib.record_document_activity(a.session.id,sample(0,20,30)).is_err());
 assert!(lib.record_document_activity(a.session.id,sample(1,90,101)).is_err());
 let a=lib.record_document_activity(a.session.id,sample(1,20,30)).unwrap();
 assert_eq!(a.covered_units(),20);assert_eq!(a.session.active_ms,10000);
 assert_eq!(lib.ebook_checkpoint(ebook.id,[9;32],100).unwrap().revision,0);
 let p=dir.path().join("Book.pdf");std::fs::write(&p,b"opaque PDF fixture").unwrap();
 let pdf=lib.import_local_media(&p).unwrap();
 let space=DocumentSpace::Pdf{pages:12};
 assert!(lib.start_document_activity(ebook.id,ebook.hash,space,0,0).is_err());
 let b=lib.start_document_activity(pdf.id,pdf.hash,space,0,0).unwrap();
 assert!(lib.record_document_activity(a.session.id,sample(2,30,40)).is_err());
 let b=lib.record_document_activity(b.session.id,sample(0,0,1)).unwrap();
 let b=lib.record_document_activity(b.session.id,sample(1,5,6)).unwrap();
 let b=lib.record_document_activity(b.session.id,sample(2,0,1)).unwrap();
 assert_eq!(b.covered_units(),2);assert_eq!(b.session.active_ms,15000);
 assert_eq!(lib.pdf_checkpoint(pdf.id,12).unwrap().page,1);
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 let p=copy.document_activity_page(None,32).unwrap();
 assert!(p.entries.iter().any(|e|e.activity==a));assert!(p.entries.iter().any(|e|e.activity==b));
 assert!(copy.record_document_activity(b.session.id,sample(3,6,7)).is_err());
}

#[test]
fn legacy_v12_migration_retains_audio_and_rejects_mismatched_document_hash(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Track.mp3");std::fs::write(&p,b"audio").unwrap();
 let track=lib.import_local_media(&p).unwrap();let audio=lib.start_audio_activity(track.id,None,0,10000).unwrap();
 let p=dir.path().join("Book.fb2");std::fs::write(&p,b"fb2 fixture").unwrap();
 let book=lib.import_local_media(&p).unwrap();drop(lib);
 let db=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 db.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; PRAGMA user_version=12;").unwrap();drop(db);
 let lib=Library::open(&root).unwrap();let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 assert!(copy.document_activity_page(None,32).unwrap().entries.is_empty());
 assert_eq!(copy.audio_activity_page(None,32).unwrap().entries[0].activity,audio);
 let a=copy.start_document_activity(book.id,book.hash,DocumentSpace::Ebook{fingerprint:[7;32],text_len:100},0,0).unwrap();
 copy.record_document_activity(a.session.id,sample(0,0,10)).unwrap();
 drop(copy);
 let db=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 db.execute("UPDATE document_activity SET source_hash=zeroblob(32)",[]).unwrap();drop(db);
 let copy=Library::open(&restored).unwrap();
 assert!(copy.document_activity_page(None,32).is_err());
 assert!(copy.backup(dir.path().join("bad")).is_err());
}
