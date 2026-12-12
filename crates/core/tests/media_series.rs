use homelibrary_core::{Library,local_media::MediaSeries};
use uuid::Uuid;

#[test]
fn series_is_revision_guarded_searchable_and_portable(){
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let source=dir.path().join("Book.mp3");std::fs::write(&source,b"audio fixture").unwrap();
 let m=lib.import_local_media(&source).unwrap();
 let checkpoint=lib.save_audio_checkpoint(m.id,1000,0).unwrap();
 let initial=lib.local_media_series(m.id).unwrap();
 assert_eq!(initial,MediaSeries::default());
 let saved=lib.save_local_media_series(m.id,MediaSeries{series:" ЦИКЛ ".into(),volume:Some(2),revision:0}).unwrap();
 assert_eq!(saved.series,"ЦИКЛ");assert_eq!(saved.revision,1);
 assert!(lib.save_local_media_series(m.id,initial).is_err());
 assert_eq!(lib.save_local_media_series(m.id,saved.clone()).unwrap(),saved);
 assert!(lib.save_local_media_series(m.id,MediaSeries{series:String::new(),..saved.clone()}).is_err());
 assert!(lib.save_local_media_series(m.id,MediaSeries{volume:Some(0),..saved.clone()}).is_err());
 assert_eq!(lib.search_media_page("цикл",Uuid::nil(),64).unwrap().items,vec![checkpoint.clone()]);
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert_eq!(copy.local_media_series(m.id).unwrap(),saved);
 assert_eq!(copy.local_audio_source(m.id).unwrap().0,checkpoint);
 let cleared=lib.save_local_media_series(m.id,MediaSeries{revision:saved.revision,..MediaSeries::default()}).unwrap();
 assert_eq!(cleared.revision,2);assert!(cleared.series.is_empty());
 assert!(lib.search_media_page("цикл",Uuid::nil(),64).unwrap().items.is_empty());
 drop(lib);
 assert_eq!(Library::open(&root).unwrap().local_media_series(m.id).unwrap(),cleared);
}

#[test]
fn legacy_v6_backup_restores_and_migrates_without_losing_metadata(){
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let source=dir.path().join("Book.mp3");std::fs::write(&source,b"legacy fixture").unwrap();
 let m=lib.import_local_media(&source).unwrap();
 let checkpoint=lib.save_audio_checkpoint(m.id,123,0).unwrap();
 let mut metadata=lib.local_media_metadata(m.id).unwrap();
 metadata.author="Legacy author".into();
 let metadata=lib.save_local_media_metadata(m.id,metadata).unwrap();
 drop(lib);
 let c=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 c.execute_batch("DROP TABLE media_series; PRAGMA user_version=6;").unwrap();drop(c);
 let lib=Library::open(&root).unwrap();
 let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert_eq!(copy.local_media_series(m.id).unwrap(),MediaSeries::default());
 assert_eq!(copy.local_media_metadata(m.id).unwrap(),metadata);
 assert_eq!(copy.local_audio_source(m.id).unwrap().0,checkpoint);
 let saved=copy.save_local_media_series(m.id,MediaSeries{series:"New series".into(),volume:None,revision:0}).unwrap();
 assert_eq!(saved.revision,1);
 drop(copy);
 let c=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 c.execute("UPDATE media_series SET revision=?1",[i64::MAX-1]).unwrap();drop(c);
 let copy=Library::open(&restored).unwrap();
 let before=copy.local_media_series(m.id).unwrap();
 assert!(copy.save_local_media_series(m.id,MediaSeries{series:"Other".into(),..before.clone()}).is_err());
 assert_eq!(copy.local_media_series(m.id).unwrap(),before);
}
