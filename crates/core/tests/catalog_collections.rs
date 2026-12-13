use homelibrary_core::{Library,local_media::{CollectionMember,SeriesKind}};
use uuid::Uuid;
#[test]
fn mixed_collection_membership_search_and_portable_restore(){
 let dir=tempfile::tempdir().unwrap();
 let mut lib=Library::open(dir.path().join("live")).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"txt").unwrap();
 let txt=lib.import_txt(p).unwrap();let tid=Uuid::parse_str(&txt.edition_id).unwrap();
 assert!(lib.collections().unwrap().is_empty());
 let c=lib.create_collection("  Избранное  ").unwrap();assert_eq!(c.name,"Избранное");
 let t=CollectionMember{kind:SeriesKind::Txt,id:tid};
 let c1=lib.set_collection_member(c.id,t.clone(),true,c.revision).unwrap();
 assert_eq!(lib.set_collection_member(c.id,t.clone(),true,c1.revision).unwrap(),c1);
 assert!(lib.set_collection_member(c.id,t.clone(),false,c.revision).is_err());
 assert!(lib.set_collection_member(c.id,CollectionMember{kind:SeriesKind::Media,id:tid},true,c1.revision).is_err());
 let mut ids=Vec::new();
 for i in 0..2{
  let p=dir.path().join(format!("{i}.mp3"));std::fs::write(&p,format!("track {i}")).unwrap();
  ids.push(lib.import_local_media(&p).unwrap().id);
 }
 let group=lib.create_audiobook("Group".into(),ids.clone()).unwrap();
 let audio=lib.save_audio_checkpoint(ids[0],100,0).unwrap();
 let group=lib.audiobook(group.id).unwrap(); // snapshot after the chapter checkpoint
 let c2=lib.set_collection_member(c.id,CollectionMember{kind:SeriesKind::Media,id:ids[0]},true,c1.revision).unwrap();
 let c3=lib.set_collection_member(c.id,CollectionMember{kind:SeriesKind::Audiobook,id:group.id},true,c2.revision).unwrap();
 let renamed=lib.rename_collection(c.id,"Read later",c3.revision).unwrap();
 let query=format!("collection:{}",c.id);
 assert_eq!(lib.search_txt_page(&query,None,64).unwrap().books,vec![txt.clone()]);
 assert_eq!(lib.search_media_page(&query,Uuid::nil(),64).unwrap().items,vec![audio.clone()]);
 assert_eq!(lib.search_audiobook_page(&query,Uuid::nil(),8).unwrap().items,vec![group.clone()]);
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();assert_eq!(copy.collections().unwrap(),vec![renamed.clone()]);
 assert!(lib.delete_collection(c.id,c3.revision).is_err());
 let c4=lib.set_collection_member(c.id,t,false,renamed.revision).unwrap();
 assert!(lib.search_txt_page(&query,None,64).unwrap().books.is_empty());
 lib.delete_collection(c.id,c4.revision).unwrap();
 assert!(lib.collections().unwrap().is_empty());
 assert_eq!(lib.list().unwrap(),vec![txt]);
 assert_eq!(lib.local_audio_source(ids[0]).unwrap().0,audio);
 assert_eq!(lib.audiobook(group.id).unwrap(),group);
}
#[test]
fn empty_and_txt_collections_preserve_txt_only_backup(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"txt").unwrap();
 let txt=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&txt.edition_id).unwrap();
 std::fs::write(root.join(".enrollment-initialized"),b"guard fixture").unwrap();
 let c=lib.create_collection("Empty").unwrap();
 let c=lib.set_collection_member(c.id,CollectionMember{kind:SeriesKind::Txt,id},true,c.revision).unwrap();
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 assert_eq!(Library::open(&restored).unwrap().collections().unwrap(),vec![c]);
 let p=dir.path().join("Track.mp3");std::fs::write(&p,b"audio").unwrap();
 lib.import_local_media(&p).unwrap();assert!(lib.backup(dir.path().join("blocked")).is_err());
}

#[test]
fn legacy_v9_snapshot_preserves_tags_and_migrates_collections(){
 use homelibrary_core::local_media::CatalogTags;
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Text.txt");std::fs::write(&p,b"legacy").unwrap();
 let txt=lib.import_txt(p).unwrap();let id=Uuid::parse_str(&txt.edition_id).unwrap();
 let tags=lib.save_catalog_tags(SeriesKind::Txt,id,CatalogTags{tags:vec!["legacy".into()],revision:0}).unwrap();
 drop(lib);
 let c=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 c.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; DROP TABLE txt_activity; DROP TABLE collection_member; DROP TABLE user_collection; PRAGMA user_version=9;").unwrap();drop(c);
 let lib=Library::open(&root).unwrap();
 let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let copy=Library::open(&restored).unwrap();
 assert!(copy.collections().unwrap().is_empty());
 assert_eq!(copy.catalog_tags(SeriesKind::Txt,id).unwrap(),tags);
 assert!(copy.create_collection(" ").is_err());
 let c=copy.create_collection("New").unwrap();
 let c=copy.set_collection_member(c.id,CollectionMember{kind:SeriesKind::Txt,id},true,c.revision).unwrap();
 assert_eq!(copy.collections().unwrap(),vec![c.clone()]);
 drop(copy);
 let db=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 db.execute("UPDATE collection_member SET id=?1",[Uuid::new_v4().as_bytes().as_slice()]).unwrap();drop(db);
 let copy=Library::open(&restored).unwrap();
 assert!(copy.backup(dir.path().join("orphaned")).is_err());
}
