use homelibrary_core::{Library,activity::PlayedInterval};
fn interval(start:u64,end:u64,elapsed_ms:u64,speed_percent:u64)->PlayedInterval{PlayedInterval{start,end,elapsed_ms,speed_percent}}
#[test]
fn actual_audio_intervals_preserve_gaps_replays_and_checkpoint(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Audio.mp3");std::fs::write(&p,b"audio fixture").unwrap();
 let item=lib.import_local_media(&p).unwrap();
 let p2=dir.path().join("Chapter2.mp3");std::fs::write(&p2,b"second chapter fixture").unwrap();
 let second_item=lib.import_local_media(&p2).unwrap();
 let group=lib.create_audiobook("Group".into(),vec![item.id,second_item.id]).unwrap();
 assert!(lib.start_audio_activity(second_item.id,Some(group.id),0,20000).is_err());
 let before=lib.save_audio_checkpoint(item.id,1000,0).unwrap();
 let a=lib.start_audio_activity(item.id,Some(group.id),1000,20000).unwrap();assert_eq!(a.covered_ms(),0);
 let a=lib.record_audio_activity(a.session.id,0,interval(1000,2000,1000,100)).unwrap();
 assert!(lib.record_audio_activity(a.session.id,0,interval(2000,3000,1000,100)).is_err());
 assert!(lib.record_audio_activity(a.session.id,1,interval(2000,9000,1000,100)).is_err());
 let a=lib.record_audio_activity(a.session.id,1,interval(9000,11000,1000,200)).unwrap();
 let a=lib.record_audio_activity(a.session.id,2,interval(1500,2500,1000,100)).unwrap();
 assert_eq!(a.covered_ms(),3500);assert_eq!(a.session.active_ms,3000);assert_eq!(a.session.spans.len(),2);
 assert!(lib.record_audio_activity(a.session.id,3,interval(19500,20500,1000,100)).is_err());
 assert_eq!(lib.local_audio_source(item.id).unwrap().0,before);
 let second=lib.start_audio_activity(item.id,None,1000,20000).unwrap();
 assert!(lib.record_audio_activity(a.session.id,3,interval(11000,12000,1000,100)).is_err());
 let page=lib.audio_activity_page(None,1).unwrap();assert!(page.next.is_some());assert_eq!(lib.audio_activity_page(page.next,1).unwrap().entries.len(),1);
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 let page=copy.audio_activity_page(None,32).unwrap();
 assert!(page.entries.iter().any(|e|e.activity==a&&e.group_title.as_deref()==Some("Group")));
 assert!(page.entries.iter().any(|e|e.activity==second));
 assert!(copy.record_audio_activity(second.session.id,0,interval(1000,2000,1000,100)).is_err());
 assert_eq!(copy.local_audio_source(item.id).unwrap().0,before);
}

#[test]
fn legacy_v11_activity_migration_and_audio_backup_validation(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let p=dir.path().join("Book.txt");std::fs::write(&p,b"txt").unwrap();
 let b=lib.import_txt(p).unwrap();let id=uuid::Uuid::parse_str(&b.edition_id).unwrap();
 let txt=lib.start_txt_activity(id,0,0).unwrap();
 let p=dir.path().join("Audio.mp3");std::fs::write(&p,b"audio").unwrap();
 let item=lib.import_local_media(&p).unwrap();drop(lib);
 let db=rusqlite::Connection::open(root.join("local-media.db")).unwrap();
 db.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; PRAGMA user_version=11;").unwrap();drop(db);
 let lib=Library::open(&root).unwrap();let backup=dir.path().join("legacy");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let mut copy=Library::open(&restored).unwrap();
 assert!(copy.audio_activity_page(None,32).unwrap().entries.is_empty());
 assert_eq!(copy.txt_activity_page(None,32).unwrap().entries[0].session,txt);
 let a=copy.start_audio_activity(item.id,None,0,10000).unwrap();
 copy.record_audio_activity(a.session.id,0,interval(0,1000,1000,100)).unwrap();
 drop(copy);
 let db=rusqlite::Connection::open(restored.join("local-media.db")).unwrap();
 db.execute("UPDATE audio_activity SET spans='0:10001'",[]).unwrap();drop(db);
 let copy=Library::open(&restored).unwrap();
 assert!(copy.backup(dir.path().join("invalid")).is_err());
}
