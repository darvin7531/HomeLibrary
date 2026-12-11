use homelibrary_core::{Library,Runtime,RuntimeConfig,media::MediaFormat};
use uuid::Uuid;
#[test]
fn offline_media_import_deduplicates_and_restores_audio_checkpoint(){
 let root=tempfile::tempdir().unwrap();let source=tempfile::tempdir().unwrap();
 let p=source.path().join("Book.mp3");let bytes=vec![42;270000];std::fs::write(&p,&bytes).unwrap();
 let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
 assert!(h.local_media_page(Uuid::nil(),64).unwrap().wait().unwrap().items.is_empty());
 let m=h.import_local_media(p.clone()).unwrap().wait().unwrap();
 assert_eq!(m.format,MediaFormat::Mp3);
 assert_eq!(h.import_local_media(p).unwrap().wait().unwrap(),m);
 let (same,object)=h.local_audio_source(m.id).unwrap().wait().unwrap();
 assert_eq!(same,m);assert_eq!(std::fs::read(object).unwrap(),bytes);
 let checkpoint=h.save_audio_checkpoint(m.id,12345,m.revision).unwrap().wait().unwrap();
 assert_eq!(checkpoint.position_ms,12345);
 assert!(h.save_audio_checkpoint(m.id,0,m.revision).unwrap().wait().is_err());
 runtime.shutdown().unwrap();
 let mut lib=Library::open(root.path()).unwrap();
 let page=lib.local_media_page(Uuid::nil(),1).unwrap();
 assert_eq!(page.items,vec![checkpoint.clone()]);assert!(page.next.is_none());
 // Portable media backups are now supported; prove a full round-trip.
 let backup=source.path().join("backup");let restored=source.path().join("restored");
 let report=lib.backup(&backup).unwrap();
 assert_eq!(Library::verify_backup(&backup).unwrap(),report);
 assert!(Library::open(&backup).is_err());
 Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 let (saved,object)=copy.local_audio_source(m.id).unwrap();
 assert_eq!(saved,checkpoint);
 assert_eq!(std::fs::read(object).unwrap(),bytes);
 assert_ne!(copy.identity().unwrap().origin_id,lib.identity().unwrap().origin_id);
 let p=source.path().join("Other.epub");std::fs::write(&p,b"opaque EPUB fixture").unwrap();
 let other=lib.import_local_media(&p).unwrap();
 assert!(!other.format.is_audio());assert!(lib.local_audio_source(other.id).is_err());
}
