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
