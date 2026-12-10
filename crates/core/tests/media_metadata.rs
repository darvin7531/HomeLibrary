use homelibrary_core::{Library,local_media::MediaMetadata};
#[test]
fn metadata_is_revision_guarded_and_independent_of_audio_progress(){
 let root=tempfile::tempdir().unwrap();let src=tempfile::tempdir().unwrap();
 let p=src.path().join("Book.mp3");std::fs::write(&p,b"opaque audio fixture").unwrap();
 let mut lib=Library::open(root.path()).unwrap();let item=lib.import_local_media(&p).unwrap();
 let initial=lib.local_media_metadata(item.id).unwrap();assert_eq!(initial.title,"Book");assert_eq!(initial.revision,0);
 let progress=lib.save_audio_checkpoint(item.id,1000,0).unwrap();
 let saved=lib.save_local_media_metadata(item.id,MediaMetadata{title:" New title ".into(),author:" Author ".into(),description:"Description".into(),revision:0}).unwrap();
 assert_eq!(saved.title,"New title");assert_eq!(saved.author,"Author");assert_eq!(saved.revision,1);
 assert!(lib.save_local_media_metadata(item.id,initial).is_err());
 assert_eq!(lib.save_local_media_metadata(item.id,saved.clone()).unwrap(),saved);
 assert!(lib.save_local_media_metadata(item.id,MediaMetadata{title:" ".into(),..saved.clone()}).is_err());
 let (m,_)=lib.local_audio_source(item.id).unwrap();assert_eq!(m.position_ms,progress.position_ms);assert_eq!(m.revision,progress.revision);assert_eq!(m.hash,item.hash);
 drop(lib);let lib=Library::open(root.path()).unwrap();
 assert_eq!(lib.local_media_metadata(item.id).unwrap(),saved);
}
