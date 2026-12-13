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
 c.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; DROP TABLE txt_activity; DROP TABLE collection_member; DROP TABLE user_collection; DROP TABLE catalog_tags; DROP TABLE txt_series; DROP TABLE audiobook_series; DROP TABLE media_series; PRAGMA user_version=6;").unwrap();drop(c);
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

#[test]
fn txt_only_series_backup_and_group_series_are_separate(){
 use homelibrary_core::local_media::SeriesKind;
 let dir=tempfile::tempdir().unwrap();
 let mut lib=Library::open(dir.path().join("live")).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"some text").unwrap();
 let txt=lib.import_txt(p).unwrap();
 let id=Uuid::parse_str(&txt.edition_id).unwrap();
 let initial=lib.catalog_series(SeriesKind::Txt,id).unwrap();
 assert_eq!(initial,MediaSeries::default());
 assert!(!dir.path().join("live/local-media.db").exists());
 let saved=lib.save_catalog_series(SeriesKind::Txt,id,MediaSeries{series:"Сказания".into(),volume:Some(1),revision:0}).unwrap();
 assert!(lib.save_catalog_series(SeriesKind::Txt,id,initial).is_err());
 assert!(lib.catalog_series(SeriesKind::Media,id).is_err());
 assert!(lib.save_catalog_series(SeriesKind::Txt,Uuid::new_v4(),saved.clone()).is_err());
 assert_eq!(lib.search_txt_page("СКАЗАНИЯ",None,64).unwrap().books,vec![txt.clone()]);
 let backup=dir.path().join("txt-backup");let restored=dir.path().join("txt-copy");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 assert_eq!(Library::open(&restored).unwrap().catalog_series(SeriesKind::Txt,id).unwrap(),saved);
 let mut chapters=Vec::new();
 for i in 0..2{
  let p=dir.path().join(format!("{i}.mp3"));std::fs::write(&p,format!("audio {i}")).unwrap();
  chapters.push(lib.import_local_media(&p).unwrap().id);
 }
 let book=lib.create_audiobook("Group".into(),chapters.clone()).unwrap();
 let book=lib.select_audiobook_chapter(book.id,1,book.revision).unwrap();
 let series=lib.save_catalog_series(SeriesKind::Audiobook,book.id,MediaSeries{series:"Сказания".into(),volume:Some(2),revision:0}).unwrap();
 assert_eq!(lib.search_audiobook_page("сказания",Uuid::nil(),8).unwrap().items,vec![book.clone()]);
 assert!(lib.catalog_series(SeriesKind::Audiobook,chapters[0]).is_err());
 assert_eq!(lib.catalog_series(SeriesKind::Media,chapters[0]).unwrap(),MediaSeries::default());
 let backup=dir.path().join("group-backup");let restored=dir.path().join("group-copy");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert_eq!(copy.catalog_series(SeriesKind::Audiobook,book.id).unwrap(),series);
 assert_eq!(copy.audiobook(book.id).unwrap(),book);
 assert_eq!(copy.catalog_series(SeriesKind::Txt,id).unwrap(),saved);
}

#[test]
fn txt_series_does_not_block_preexisting_txt_only_backup_guard(){
 use homelibrary_core::local_media::SeriesKind;
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"text").unwrap();
 let book=lib.import_txt(p).unwrap();
 let id=Uuid::parse_str(&book.edition_id).unwrap();
 // This fixture exercises the conservative marker-based guard, not a
 // full enrollment protocol or restoration of device trust.
 std::fs::write(root.join(".enrollment-initialized"),b"guard fixture").unwrap();
 lib.backup(dir.path().join("before")).unwrap();
 let s=lib.save_catalog_series(SeriesKind::Txt,id,MediaSeries{series:"Series".into(),volume:None,revision:0}).unwrap();
 let snapshot=dir.path().join("after");
 lib.backup(&snapshot).unwrap();
 let restored=dir.path().join("restored");
 Library::restore_backup(&snapshot,&restored).unwrap();
 assert!(!restored.join(".enrollment-initialized").exists());
 assert_eq!(Library::open(&restored).unwrap().catalog_series(SeriesKind::Txt,id).unwrap(),s);
 // Do not turn the exception into an enrolled media export path.
 let orphan=root.join("media/objects/untracked");
 std::fs::write(&orphan,b"bytes").unwrap();
 assert!(lib.backup(dir.path().join("blocked-by-object")).is_err());
 std::fs::remove_file(orphan).unwrap();
 let p=dir.path().join("Track.mp3");std::fs::write(&p,b"audio").unwrap();
 lib.import_local_media(&p).unwrap();
 assert!(lib.backup(dir.path().join("blocked-by-media")).is_err());
}
