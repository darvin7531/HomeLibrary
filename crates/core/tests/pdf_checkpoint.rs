use homelibrary_core::{Library,local_media::PdfCheckpoint};
#[test]
fn pdf_checkpoint_restores_exact_page_and_refuses_conflicts(){
 let root=tempfile::tempdir().unwrap();let src=tempfile::tempdir().unwrap();
 let path=src.path().join("Book.pdf");std::fs::write(&path,b"opaque PDF fixture").unwrap();
 let mut lib=Library::open(root.path()).unwrap();let item=lib.import_local_media(&path).unwrap();
 let (_,p)=lib.local_pdf_source(item.id).unwrap();assert_eq!(std::fs::read(p).unwrap(),b"opaque PDF fixture");
 let start=lib.pdf_checkpoint(item.id,10).unwrap();assert_eq!(start.page,1);
 let saved=lib.save_pdf_checkpoint(item.id,PdfCheckpoint{page:7,..start}).unwrap();
 assert_eq!(saved.revision,1);assert!(lib.save_pdf_checkpoint(item.id,start).is_err());
 assert!(lib.pdf_checkpoint(item.id,11).is_err());
 assert!(lib.save_pdf_checkpoint(item.id,PdfCheckpoint{page:0,..saved}).is_err());
 drop(lib);let lib=Library::open(root.path()).unwrap();
 assert_eq!(lib.pdf_checkpoint(item.id,10).unwrap(),saved);
}
