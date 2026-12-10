use homelibrary_core::{Library,local_media::EbookCheckpoint};
#[test]
fn ebook_coordinate_is_bound_to_extraction_and_persists(){
 let root=tempfile::tempdir().unwrap();let source=tempfile::tempdir().unwrap();
 let p=source.path().join("Book.fb2");std::fs::write(&p,b"<FictionBook/>").unwrap();
 let mut lib=Library::open(root.path()).unwrap();
 let item=lib.import_local_media(&p).unwrap();
 let (_,verified)=lib.local_ebook_source(item.id).unwrap();assert_eq!(std::fs::read(verified).unwrap(),b"<FictionBook/>");
 let start=lib.ebook_checkpoint(item.id,[1;32],100).unwrap();assert_eq!(start.revision,0);
 let saved=lib.save_ebook_checkpoint(item.id,EbookCheckpoint{byte_offset:27,..start}).unwrap();
 assert_eq!(saved.revision,1);assert!(lib.save_ebook_checkpoint(item.id,start).is_err());
 assert!(lib.ebook_checkpoint(item.id,[2;32],100).is_err());
 assert!(lib.save_ebook_checkpoint(item.id,EbookCheckpoint{byte_offset:101,..saved}).is_err());
 drop(lib);
 let lib=Library::open(root.path()).unwrap();
 assert_eq!(lib.ebook_checkpoint(item.id,[1;32],100).unwrap(),saved);
}
