use homelibrary_core::{Library,local_media::{CatalogTags,SeriesKind,MediaSeries}};
use uuid::Uuid;

#[test]
fn tags_all_namespaces_search_backup_and_clear(){
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"text").unwrap();
 let txt=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&txt.edition_id).unwrap();
 assert_eq!(lib.catalog_tags(SeriesKind::Txt,id).unwrap(),CatalogTags::default());
 assert!(!root.join("local-media.db").exists());
 assert!(lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["x".into()],revision:1}).is_err());
 assert!(!root.join("local-media.db").exists());
 let tags=lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec![" ФЭНТЕЗИ ".into(),"любимое".into(),"фэнтези".into()],revision:0}).unwrap();
 assert_eq!(tags.tags,vec!["любимое","фэнтези"]);assert_eq!(tags.revision,1);
 assert_eq!(lib.search_txt_page("tag:ФЭНТЕЗИ",None,64).unwrap().books,vec![txt.clone()]);
 assert!(lib.search_txt_page("tag:фэнт",None,64).unwrap().books.is_empty());
 assert_eq!(lib.search_txt_page("фэнт",None,64).unwrap().books,vec![txt.clone()]);
 assert!(lib.save_catalog_tags(SeriesKind::Media,id,tags.clone()).is_err());
 let mut ids=Vec::new();
 for i in 0..2{
  let p=dir.path().join(format!("{i}.mp3"));std::fs::write(&p,format!("track {i}")).unwrap();
  ids.push(lib.import_local_media(&p).unwrap().id);
 }
 let audio=lib.save_audio_checkpoint(ids[0],123,0).unwrap();
 let group=lib.create_audiobook("Group".into(),ids.clone()).unwrap();
 let group=lib.select_audiobook_chapter(group.id,1,group.revision).unwrap();
 let m=lib.save_catalog_tags(SeriesKind::Media,ids[0],CatalogTags{tags:vec!["audio".into()],revision:0}).unwrap();
 let g=lib.save_catalog_tags(SeriesKind::Audiobook,group.id,CatalogTags{tags:vec!["group".into()],revision:0}).unwrap();
 assert_eq!(lib.search_media_page("tag:audio",Uuid::nil(),64).unwrap().items,vec![audio.clone()]);
 assert_eq!(lib.search_audiobook_page("tag:group",Uuid::nil(),8).unwrap().items,vec![group.clone()]);
 assert_eq!(lib.catalog_tags(SeriesKind::Media,ids[1]).unwrap(),CatalogTags::default());
 let series=lib.save_catalog_series(SeriesKind::Txt,id,MediaSeries{series:"Cycle".into(),volume:Some(1),revision:0}).unwrap();
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert_eq!(copy.catalog_tags(SeriesKind::Txt,id).unwrap(),tags);
 assert_eq!(copy.catalog_tags(SeriesKind::Media,ids[0]).unwrap(),m);
 assert_eq!(copy.catalog_tags(SeriesKind::Audiobook,group.id).unwrap(),g);
 assert_eq!(copy.catalog_series(SeriesKind::Txt,id).unwrap(),series);
 assert_eq!(copy.audiobook(group.id).unwrap(),group);
 assert_eq!(copy.local_audio_source(ids[0]).unwrap().0,audio);
 let clear=lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec![],revision:tags.revision}).unwrap();
 assert_eq!(clear.revision,2);assert!(clear.tags.is_empty());
 assert!(lib.save_catalog_tags(SeriesKind::Txt,id,tags).is_err());
 assert!(lib.search_txt_page("tag:фэнтези",None,64).unwrap().books.is_empty());
 assert!(lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["a,b".into()],revision:2}).is_err());
 assert!(lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["a".into();33],revision:2}).is_err());
}

#[test]
fn txt_tags_only_preserve_existing_portable_export(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"txt").unwrap();
 let book=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&book.edition_id).unwrap();
 std::fs::write(root.join(".enrollment-initialized"),b"guard fixture").unwrap();
 let saved=lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["read".into()],revision:0}).unwrap();
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 assert_eq!(Library::open(&restored).unwrap().catalog_tags(SeriesKind::Txt,id).unwrap(),saved);
 let p=dir.path().join("Track.mp3");std::fs::write(&p,b"audio").unwrap();
 lib.import_local_media(&p).unwrap();
 assert!(lib.backup(dir.path().join("blocked")).is_err());
}

#[test]
fn legacy_v8_snapshot_preserves_series_and_migrates_tags(){
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"legacy").unwrap();
 let txt=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&txt.edition_id).unwrap();
 let series=lib.save_catalog_series(SeriesKind::Txt,id,MediaSeries{series:"Old cycle".into(),volume:Some(3),revision:0}).unwrap();
 drop(lib);
 let c=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 c.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; DROP TABLE txt_activity; DROP TABLE collection_member; DROP TABLE user_collection; DROP TABLE catalog_tags; PRAGMA user_version=8;").unwrap();drop(c);
 let lib=Library::open(&root).unwrap();
 let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert_eq!(copy.catalog_tags(SeriesKind::Txt,id).unwrap(),CatalogTags::default());
 assert_eq!(copy.catalog_series(SeriesKind::Txt,id).unwrap(),series);
 let tags=copy.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["new".into()],revision:0}).unwrap();
 assert_eq!(tags.revision,1);
 assert_eq!(copy.catalog_series(SeriesKind::Txt,id).unwrap(),series);
 drop(copy);
 let c=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 c.execute("UPDATE catalog_tags SET tags='BAD'",[]).unwrap();drop(c);
 let copy=Library::open(&restored).unwrap();
 assert!(copy.catalog_tags(SeriesKind::Txt,id).is_err());
 assert!(copy.backup(dir.path().join("corrupt")).is_err());
}
