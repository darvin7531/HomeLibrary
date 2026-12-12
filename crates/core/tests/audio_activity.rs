use homelibrary_core::{Library,activity::PlayedInterval};
fn interval(start:u64,end:u64,elapsed_ms:u64,speed_percent:u64)->PlayedInterval{PlayedInterval{start,end,elapsed_ms,speed_percent}}
#[test]
fn actual_audio_intervals_preserve_gaps_replays_and_checkpoint(){
 let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();let p=dir.path().join("Audio.mp3");std::fs::write(&p,b"audio fixture").unwrap();
 let item=lib.import_local_media(&p).unwrap();
 let group=lib.create_audiobook("Group".into(),vec![item.id]).unwrap();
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
