use homelibrary_core::{Library,Runtime,RuntimeConfig,history::*};
use sha2::{Digest,Sha256};
use uuid::Uuid;

#[test]
fn view_distinguishes_opened_active_and_coverage_and_keeps_archived_runs(){
 let dir=tempfile::tempdir().unwrap();
 let root=dir.path().join("live");
 let mut lib=Library::open(&root).unwrap();
 let text="aмир hello";let p=dir.path().join("Book.txt");std::fs::write(&p,text).unwrap();
 let b=lib.import_txt(p).unwrap();let edition=Uuid::parse_str(&b.edition_id).unwrap();
 let scope=lib.init_history().unwrap();let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
 let space=TextSpace{edition,resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:text.len() as u64};
 let append=|lib:&mut Library,event|lib.history_append(scope,Uuid::new_v4(),&LocalHistoryCommand::Record(event)).unwrap();
 let start=append(&mut lib,Event::RunStarted{profile,run:Uuid::new_v4(),kind:RunKind::Initial,space:space.clone()});
 let session=Uuid::new_v4();
 append(&mut lib,Event::PositionRecorded{run_start:start.id,session,byte_offset:7,kind:PositionKind::Opened,supersedes:None});
 let read=append(&mut lib,Event::TraversalRecorded{run_start:start.id,session,interval:Interval{start:0,end:3},supersedes:None});
 append(&mut lib,Event::PositionRecorded{run_start:start.id,session,byte_offset:7,kind:PositionKind::Active,supersedes:Some(read.id)});
 let reread=append(&mut lib,Event::RunStarted{profile,run:Uuid::new_v4(),kind:RunKind::Reread,space});
 let before=lib.mixed_records(scope).unwrap();let saved=lib.resume(&b.edition_id).unwrap();
 let first=lib.local_history_page(scope,None,1).unwrap();
 assert!(first.active_scope&&first.complete);assert_eq!(first.next,Some(start.id));
 let row=&first.runs[0];assert_eq!(row.book,Some(b.clone()));assert_eq!(row.opened_events,1);assert_eq!(row.active_events,2);assert_eq!(row.covered_bytes,3);assert_eq!(row.coverage_events,1);
 let second=lib.local_history_page(scope,first.next,1).unwrap();
 assert_eq!(second.runs[0].start,reread.id);assert_eq!(second.runs[0].covered_bytes,0);assert!(second.next.is_none());
 assert!(lib.local_history_page(scope,None,0).is_err());
 assert_eq!(lib.mixed_records(scope).unwrap(),before);assert_eq!(lib.resume(&b.edition_id).unwrap(),saved);
 let backup=dir.path().join("backup");let restored=dir.path().join("restored");
 lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
 let rt=Runtime::start(&restored,RuntimeConfig::default()).unwrap();let h=rt.handle();
 let page=h.local_history_page(scope,None,16).unwrap().wait().unwrap();
 assert!(!page.active_scope);assert_eq!(page.runs.len(),2);assert_eq!(page.runs[0].covered_bytes,3);
 rt.shutdown().unwrap();
}

#[test]
fn unmatched_coordinate_is_not_linked_to_current_book(){
 let dir=tempfile::tempdir().unwrap();
 let mut lib=Library::open(dir.path().join("live")).unwrap();
 let p=dir.path().join("Book.txt");std::fs::write(&p,b"book").unwrap();
 let b=lib.import_txt(p).unwrap();
 let scope=lib.init_history().unwrap();let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
 lib.history_append(scope,Uuid::new_v4(),&LocalHistoryCommand::Record(Event::RunStarted{profile,run:Uuid::new_v4(),kind:RunKind::Initial,space:TextSpace{edition:Uuid::parse_str(&b.edition_id).unwrap(),resource_hash:[0;32],byte_len:4}})).unwrap();
 let page=lib.local_history_page(scope,None,16).unwrap();
 assert!(page.runs[0].book.is_none());assert_eq!(page.runs[0].covered_bytes,0);
}
