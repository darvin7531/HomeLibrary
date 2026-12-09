use super::{Runtime, RuntimeConfig, JobState, queue::Lane};
use crate::{Error, Library};
use std::{sync::mpsc, time::Duration};
use tempfile::tempdir;

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn reserved_control_capacity_and_priority() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig { control_capacity: 1, bulk_capacity: 1 }).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocker = h.submit(Lane::Bulk, move |_| {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(blocker.state(), JobState::Running);
    let (order_tx, order_rx) = mpsc::channel();
    let bulk_tx = order_tx.clone();
    let bulk = h.submit(Lane::Bulk, move |_| { bulk_tx.send("bulk").unwrap(); Ok(()) }).unwrap();
    assert_eq!(bulk.state(), JobState::Queued);
    assert!(matches!(h.verify(), Err(Error::QueueFull("bulk"))));
    let control = h.submit(Lane::Control, move |_| { order_tx.send("control").unwrap(); Ok(()) }).unwrap();
    assert!(matches!(h.identity(), Err(Error::QueueFull("control"))));
    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    assert_eq!(order_rx.recv_timeout(TIMEOUT).unwrap(), "control");
    assert_eq!(order_rx.recv_timeout(TIMEOUT).unwrap(), "bulk");
    blocker.wait().unwrap();
    control.wait().unwrap();
    bulk.wait().unwrap();
    assert!(matches!(h.list(), Err(Error::RuntimeClosed)));
    assert!(Library::open(dir.path()).is_ok());
}

#[test]
fn bulk_cannot_starve_behind_control_burst() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig { control_capacity: 16, bulk_capacity: 2 }).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocker = h.submit(Lane::Bulk, move |_| {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut tickets = Vec::new();
    for i in 0..12 {
        let tx = tx.clone();
        tickets.push(h.submit(Lane::Control, move |_| { tx.send(i).unwrap(); Ok(()) }).unwrap());
    }
    let bulk = h.submit(Lane::Bulk, move |_| { tx.send(99).unwrap(); Ok(()) }).unwrap();
    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    let order: Vec<_> = (0..13).map(|_| rx.recv_timeout(TIMEOUT).unwrap()).collect();
    assert_eq!(order, vec![0,1,2,3,4,5,6,7,99,8,9,10,11]);
    blocker.wait().unwrap();
    bulk.wait().unwrap();
    for ticket in tickets { ticket.wait().unwrap(); }
}

#[test]
fn worker_panic_disconnects_pending_tickets_and_closes_admission() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = h.submit(Lane::Bulk, move |_| -> crate::Result<()> {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        panic!("test worker failure");
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let pending = h.identity().unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(rt.shutdown(), Err(Error::WorkerStopped)));
    assert_eq!(pending.state(), JobState::WorkerStopped);
    assert!(matches!(pending.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(running.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(h.identity(), Err(Error::RuntimeClosed)));
    assert!(Library::open(dir.path()).is_ok());
}

#[test]
fn checkpoint_advances_during_real_import_file_phases() {
    use super::io::IoPhase;
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("existing.txt");
    let incoming = dir.path().join("incoming.txt");
    std::fs::write(&source, "Hello, мир!").unwrap();
    std::fs::write(&incoming, "Another book").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let old = lib.import_txt(source).unwrap();
    drop(lib);
    let (phase_tx, phase_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig { control_capacity: 1, bulk_capacity: 1 }, move |phase| {
        if matches!(phase, IoPhase::Stage | IoPhase::Publish) {
            phase_tx.send(phase).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
        }
    }).unwrap();
    let h = rt.handle();
    let importing = h.import_txt(incoming).unwrap();
    assert_eq!(phase_rx.recv_timeout(TIMEOUT).unwrap(), IoPhase::Stage);
    let snapshot = dir.path().join("snapshot");
    let backup = h.backup(&snapshot).unwrap();
    assert_eq!(backup.state(), JobState::Queued);
    assert!(matches!(h.verify(), Err(Error::QueueFull("bulk"))));
    // The test blocks the actual file executor before stage/publish. The
    // checkpoint must finish without releasing that executor.
    let cp = h.save_checkpoint(&old.edition_id, 7, 0).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(cp.wait()); });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision, 1);
    release_tx.send(()).unwrap();
    assert_eq!(phase_rx.recv_timeout(TIMEOUT).unwrap(), IoPhase::Publish);
    let status = h.import_status().unwrap().wait().unwrap();
    assert_eq!(status.last().unwrap().state, "pending");
    assert_eq!(h.list().unwrap().wait().unwrap().len(), 1);
    let cp = h.save_checkpoint(&old.edition_id, 9, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(cp.wait()); });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision, 2);
    assert_eq!(backup.state(), JobState::Queued);
    release_tx.send(()).unwrap();
    // Closing public admission must not discard an internal completion.
    rt.shutdown().unwrap();
    assert_eq!(importing.wait().unwrap().title, "incoming");
    assert_eq!(backup.wait().unwrap().books, 2);
    assert_eq!(Library::verify_backup(snapshot).unwrap().books, 2);
    let lib = Library::open(root).unwrap();
    assert_eq!(lib.resume(&old.edition_id).unwrap().byte_offset, 9);
}

#[test]
fn file_executor_panic_preserves_pending_intent_and_releases_root() {
    use super::io::IoPhase;
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    std::fs::write(&source, "Recoverable").unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig::default(), move |phase| {
        if phase == IoPhase::Publish {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            panic!("test file executor failure");
        }
    }).unwrap();
    let h = rt.handle();
    let import = h.import_txt(&source).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(matches!(Library::open(&root), Err(Error::Busy)));
    let queued = h.verify().unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(rt.shutdown(), Err(Error::WorkerStopped)));
    assert!(matches!(import.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(queued.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(h.list(), Err(Error::RuntimeClosed)));
    std::fs::remove_file(source).unwrap();
    let lib = Library::open(root).unwrap();
    assert_eq!(lib.list().unwrap().len(), 1);
    assert!(lib.verify().unwrap()[0].valid);
}

#[test]
fn read_and_verify_do_not_block_checkpoint_commands() {
    use super::io::IoPhase;
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    std::fs::write(&source, "Hello, мир!").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(source).unwrap();
    drop(lib);
    let (phase_tx, phase_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig::default(), move |phase| {
        if matches!(phase, IoPhase::Read | IoPhase::Verify) {
            phase_tx.send(phase).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
        }
    }).unwrap();
    let h = rt.handle();
    let read = h.read_text(&book.edition_id).unwrap();
    assert_eq!(phase_rx.recv_timeout(TIMEOUT).unwrap(), IoPhase::Read);
    let cp = h.save_checkpoint(&book.edition_id, 7, 0).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(cp.wait()); });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision, 1);
    let verify = h.verify().unwrap();
    assert_eq!(verify.state(), JobState::Queued);
    release_tx.send(()).unwrap();
    assert_eq!(read.wait().unwrap(), "Hello, мир!");
    assert_eq!(phase_rx.recv_timeout(TIMEOUT).unwrap(), IoPhase::Verify);
    let cp = h.save_checkpoint(&book.edition_id, 9, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(cp.wait()); });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision, 2);
    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    assert!(verify.wait().unwrap()[0].valid);
    assert_eq!(Library::open(root).unwrap().resume(&book.edition_id).unwrap().byte_offset, 9);
}

#[test]
fn catalog_verification_uses_file_executor_and_preserves_control_lane(){
    use super::io::IoPhase;
    use crate::history::{TextSpace,RunKind};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    std::fs::write(&source,"Hello, мир!").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
    let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest("Hello, мир!".as_bytes()).into(),byte_len:book.bytes as u64};
    drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let publication=h.publish_txt_catalog(scope,space.clone(),Uuid::from_u128(1),Uuid::from_u128(2)).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let cp=h.save_checkpoint(&book.edition_id,7,0).unwrap();
    let (tx,rx)=mpsc::channel();std::thread::spawn(move ||{let _=tx.send(cp.wait());});
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision,1);
    release_tx.send(()).unwrap();publication.wait().unwrap();
    let start=h.start_catalog_run(scope,Uuid::from_u128(3),space.clone(),Uuid::from_u128(4),RunKind::Initial).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let identity=h.identity().unwrap();let (tx,rx)=mpsc::channel();
    std::thread::spawn(move ||{let _=tx.send(identity.wait());});rx.recv_timeout(TIMEOUT).unwrap().unwrap();
    release_tx.send(()).unwrap();let run=start.wait().unwrap();
    let resume=h.catalog_reading_state(scope,space.edition,run.id).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();release_tx.send(()).unwrap();resume.wait().unwrap();
    let read=h.read_catalog_txt(scope,space.edition).unwrap();phase_rx.recv_timeout(TIMEOUT).unwrap();
    release_tx.send(()).unwrap();rt.shutdown().unwrap();assert_eq!(read.wait().unwrap(),"Hello, мир!");
}

#[test]
fn catalog_read_observation_rejects_external_same_count_corruption(){
    use super::io::IoPhase;
    use crate::{history::TextSpace,catalog::{EntityId,EntityKind,LocalCatalogCommand,Fields}};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    std::fs::write(&source,"Hello, мир!").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
    let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest("Hello, мир!".as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,Uuid::from_u128(1),Uuid::from_u128(2)).unwrap();
    // Corrupt an unrelated fact: link/physical readback alone cannot see it.
    lib.catalog_append(scope,Uuid::from_u128(3),&LocalCatalogCommand::Create{
        entity:EntityId{kind:EntityKind::Work,id:Uuid::from_u128(100)},parent:None,fields:Fields::new()}).unwrap();drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let read=h.read_catalog_txt(scope,space.edition).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let db=rusqlite::Connection::open(root.join("library.db")).unwrap();
    let original:Vec<u8>=db.query_row("SELECT digest FROM history_operation WHERE seq=3",[],|r|r.get(0)).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32) WHERE seq=3",[]).unwrap();
    release_tx.send(()).unwrap();assert!(read.wait().is_err());
    db.execute("UPDATE history_operation SET digest=?1 WHERE seq=3",[original]).unwrap();
    let read=h.read_catalog_txt(scope,space.edition).unwrap();phase_rx.recv_timeout(TIMEOUT).unwrap();
    release_tx.send(()).unwrap();assert_eq!(read.wait().unwrap(),"Hello, мир!");
    drop(db);rt.shutdown().unwrap();
}

#[test]
fn catalog_read_observation_refreshes_own_hidden_generation_and_refuses_strict_retry(){
    use super::io::IoPhase;
    use crate::{history::{TextSpace,RunKind},catalog::{EntityId,EntityKind,EditTarget,LocalCatalogCommand}};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    std::fs::write(&source,"Hello, мир!").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest("Hello, мир!".as_bytes()).into(),byte_len:book.bytes as u64};
    let link=lib.publish_txt_catalog(scope,&space,Uuid::from_u128(1),Uuid::from_u128(2)).unwrap();
    let run=lib.start_catalog_run(scope,Uuid::from_u128(3),&space,Uuid::from_u128(4),RunKind::Initial).unwrap();
    let entity=EntityId{kind:EntityKind::Work,id:link.work};
    let state=lib.mixed_replay(scope).unwrap();let cmd=LocalCatalogCommand::Delete{
        target:EditTarget{entity,generation:link.work_creation,parent_generation:None},
        expected:state.catalog().unwrap().entities[&entity].generation_context()};drop(state);drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let retry=h.start_catalog_run(scope,Uuid::from_u128(3),space.clone(),Uuid::from_u128(4),RunKind::Initial).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    // Test-only injection into the same SQLite owner, so data_version alone
    // cannot detect this. Production catalog mutation is normally bulk.
    h.submit(Lane::Control,move |lib|lib.catalog_append(scope,Uuid::from_u128(5),&cmd)).unwrap().wait().unwrap();
    release_tx.send(()).unwrap();assert!(retry.wait().is_err());
    assert!(h.read_catalog_txt(scope,space.edition).unwrap().wait().is_err());
    assert!(h.catalog_reading_state(scope,space.edition,run.id).unwrap().wait().is_err());
    assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap().len(),4);
    rt.shutdown().unwrap();
}

#[test]
fn catalog_resume_observation_refreshes_draft_after_control_commit(){
    use super::io::IoPhase;
    use crate::history::{TextSpace,RunKind,ProducerClaim,DraftWrite,Recommendation};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    std::fs::write(&source,"Hello, мир!").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest("Hello, мир!".as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,Uuid::from_u128(1),Uuid::from_u128(2)).unwrap();
    let run=lib.start_catalog_run(scope,Uuid::from_u128(3),&space,Uuid::from_u128(4),RunKind::Initial).unwrap();
    let session=Uuid::from_u128(5);
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:run.id,session,expected_generation:0}).unwrap();
    drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let resume=h.catalog_reading_state(scope,space.edition,run.id).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let draft=h.save_fenced_checkpoint(lease,DraftWrite{scope,edition:space.edition,run_start:run.id,
        session,byte_offset:7,expected_revision:0}).unwrap().wait().unwrap();
    release_tx.send(()).unwrap();let result=resume.wait().unwrap();
    assert_eq!(result.draft,Some(draft));assert_eq!(result.history.recommendation,Recommendation::Incomplete);
    assert!(result.history.coverage.is_empty());rt.shutdown().unwrap();
}


#[test]
fn shared_catalog_read_preserves_remote_run_and_refreshes_draft_after_io(){
    use super::io::IoPhase;
    use crate::{history::*,mixed_journal::encode_mixed};
    use sha2::{Digest,Sha256};
    use std::{collections::{BTreeMap,BTreeSet},str::FromStr};
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    let text="Hello, мир!";
    std::fs::write(&source,text).unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let profile=Uuid::from_str(&lib.identity().unwrap().profile_id).unwrap();
    let space=TextSpace{edition:Uuid::from_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let remote=OpId{origin:u(100),seq:1};let pos=OpId{origin:u(100),seq:2};
    let op=|id,event|Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event};
    let records=vec![
        encode_mixed(&op(remote,Event::RunStarted{profile,run:u(101),kind:RunKind::Initial,
            space:TextSpace{edition:u(102),..space.clone()}}).into()).unwrap(),
        encode_mixed(&op(pos,Event::PositionRecorded{run_start:remote,session:u(103),byte_offset:7,
            kind:PositionKind::Active,supersedes:None}).into()).unwrap()];
    lib.mixed_store(scope,&records).unwrap();
    let initial=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    assert_eq!(initial.history.runs,BTreeSet::from([anchor.id,remote]));
    assert_eq!(initial.history.candidate_runs,BTreeMap::from([(pos,remote)]));
    assert!(matches!(initial.history.recommendation,Recommendation::Auto{candidate,byte_offset:7,..} if candidate==pos));
    assert!(initial.drafts.is_empty());
    let context=initial.history.choice_context();
    assert_eq!(initial.prepare_shared_choice(&context,pos).unwrap().selected,pos);
    assert!(lib.catalog_shared_reading_state(scope,space.edition,remote).is_err());
    let session=u(5);
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:anchor.id,session,expected_generation:0}).unwrap();
    let before=lib.mixed_records(scope).unwrap();drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let read=h.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let draft=h.save_fenced_checkpoint(lease,DraftWrite{scope,edition:space.edition,run_start:anchor.id,
        session,byte_offset:9,expected_revision:0}).unwrap().wait().unwrap();
    release_tx.send(()).unwrap();
    let result=read.wait().unwrap();
    assert_eq!(result.drafts,vec![draft]);
    assert_eq!(result.prepare_shared_choice(&context,pos),Err(SharedChoiceError::Incomplete));
    assert_eq!(result.history.recommendation,Recommendation::Incomplete);
    assert_eq!(result.history.candidate_runs,initial.history.candidate_runs);
    assert!(result.history.coverage.is_empty());
    assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap(),before);
    rt.shutdown().unwrap();
}

#[test]
fn shared_catalog_read_rechecks_visibility_on_completion(){
    use super::io::IoPhase;
    use crate::{history::{TextSpace,RunKind},catalog::{EntityId,EntityKind,EditTarget,LocalCatalogCommand}};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    std::fs::write(&source,"Hello, мир!").unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest("Hello, мир!".as_bytes()).into(),byte_len:book.bytes as u64};
    let link=lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let run=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let entity=EntityId{kind:EntityKind::Work,id:link.work};
    let state=lib.mixed_replay(scope).unwrap();let cmd=LocalCatalogCommand::Delete{
        target:EditTarget{entity,generation:link.work_creation,parent_generation:None},
        expected:state.catalog().unwrap().entities[&entity].generation_context()};drop(state);drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let read=h.catalog_shared_reading_state(scope,space.edition,run.id).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    h.submit(Lane::Control,move |lib|lib.catalog_append(scope,u(5),&cmd)).unwrap().wait().unwrap();
    release_tx.send(()).unwrap();assert!(read.wait().is_err());
    assert!(h.catalog_shared_reading_state(scope,space.edition,run.id).unwrap().wait().is_err());
    rt.shutdown().unwrap();
}


#[test]
fn shared_catalog_read_refuses_corrupt_asset_and_blocks_choice_for_other_run_draft(){
    use crate::history::*;
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    let text="Hello, мир!";
    std::fs::write(&source,text).unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let pos=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    let reread=lib.start_catalog_run(scope,u(7),&space,u(8),RunKind::Reread).unwrap();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    let context=view.history.choice_context();
    assert_eq!(view.prepare_shared_choice(&context,pos.id).unwrap().selected,pos.id);
    assert!(!view.history.runs.contains(&reread.id));
    assert!(lib.catalog_shared_reading_state(scope,space.edition,reread.id).is_err());
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,
        run_start:reread.id,session:u(9),expected_generation:0}).unwrap();
    let draft=lib.save_fenced_checkpoint(&lease,&DraftWrite{scope,edition:space.edition,
        run_start:reread.id,session:u(9),byte_offset:9,expected_revision:0}).unwrap();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    assert_eq!(view.history.choice_context(),context);
    assert_eq!(view.drafts,vec![draft]);
    assert_eq!(view.prepare_shared_choice(&context,pos.id),Err(SharedChoiceError::Incomplete));
    let before=lib.mixed_records(scope).unwrap();
    let object=root.join("objects").join(&book.hash);
    let mut broken=text.as_bytes().to_vec();broken[0]=b'J';
    std::fs::write(&object,broken).unwrap();
    assert!(lib.catalog_shared_reading_state(scope,space.edition,anchor.id).is_err());
    std::fs::write(&object,text).unwrap();
    assert_eq!(lib.mixed_records(scope).unwrap(),before);
    assert_eq!(lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap(),view);
}


#[test]
fn received_shared_choice_survives_reopen_and_derived_rebuild_but_local_bypass_refuses(){
    use crate::{history::*,mixed_journal::encode_mixed};
    use sha2::{Digest,Sha256};
    use std::collections::BTreeMap;
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    let text="Hello, мир!";
    std::fs::write(&source,text).unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let local=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    let remote=OpId{origin:u(100),seq:1};let pos=OpId{origin:u(100),seq:2};
    let op=|id,event|Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event};
    let records=vec![
        encode_mixed(&op(remote,Event::RunStarted{profile,run:u(101),kind:RunKind::Initial,
            space:TextSpace{edition:u(102),..space.clone()}}).into()).unwrap(),
        encode_mixed(&op(pos,Event::PositionRecorded{run_start:remote,session:u(103),byte_offset:9,
            kind:PositionKind::Active,supersedes:None}).into()).unwrap()];
    lib.mixed_store(scope,&records).unwrap();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    let intent=view.prepare_shared_choice(&view.history.choice_context(),local.id).unwrap();
    let original=lib.mixed_records(scope).unwrap();
    assert!(lib.history_append(scope,u(99),&LocalHistoryCommand::Record(intent.event())).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),original);
    let old_index=lib.rebuild_journal_index(scope).unwrap();
    let decision=OpId{origin:u(100),seq:3};
    let bytes=encode_operation(&op(decision,intent.event())).unwrap();
    lib.mixed_store(scope,std::slice::from_ref(&bytes)).unwrap();
    let update=lib.update_journal_index(scope).unwrap();
    assert_eq!(update.inserted,1);
    assert_eq!(update.report.records,old_index.records+1);
    assert!(update.affected.contains(&decision));
    lib.verify_journal_index(scope).unwrap();
    lib.rebuild_projection_revision(scope).unwrap();
    let checked=lib.verify_projection_revision(scope).unwrap();
    assert_eq!(checked.state().verified_initial(anchor.id,text.as_bytes()).unwrap().shared_choices,
        std::collections::BTreeSet::from([decision]));
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    assert_eq!(view.history.recommendation,Recommendation::Auto{candidate:local.id,byte_offset:7,
        reason:ResumeReason::ExplicitChoice});
    let inventory=lib.mixed_records(scope).unwrap();drop(lib);
    let lib=Library::open(&root).unwrap();
    assert_eq!(lib.mixed_records(scope).unwrap(),inventory);
    assert!(inventory.contains(&bytes));
    assert_eq!(lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap(),view);
}


#[test]
fn shared_choice_local_commit_is_atomic_and_retry_survives_stale_context_and_missing_asset(){
    use crate::{history::*,mixed_journal::CatalogSharedChoice};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    let text="Hello, мир!";
    std::fs::write(&source,text).unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let p=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    let q=lib.history_append(scope,u(7),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(8),byte_offset:9,kind:PositionKind::Active,supersedes:None})).unwrap();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    let intent=view.prepare_shared_choice(&view.history.choice_context(),p.id).unwrap();
    let command=CatalogSharedChoice{request:u(10),edition:space.edition,anchor:anchor.id,intent};
    let before=lib.mixed_records(scope).unwrap();
    let db=rusqlite::Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER shared_choice_test_abort BEFORE INSERT ON history_local_request
        BEGIN SELECT RAISE(ABORT,'test receipt failure'); END;").unwrap();
    assert!(lib.choose_catalog_shared_resume(&command).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),before);
    db.execute_batch("DROP TRIGGER shared_choice_test_abort;").unwrap();drop(db);
    let op=lib.choose_catalog_shared_resume(&command).unwrap();
    assert_eq!(op.event,command.intent.event());
    assert_eq!(op.id.seq,q.id.seq+1);
    let current=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    assert_eq!(current.history.recommendation,Recommendation::Auto{candidate:p.id,byte_offset:7,reason:ResumeReason::ExplicitChoice});
    assert_eq!(current.history.candidates,view.history.candidates);
    let mut stale=command.clone();stale.request=u(11);
    assert!(lib.choose_catalog_shared_resume(&stale).is_err());
    let mut reused=command.clone();reused.intent.selected=q.id;
    assert!(lib.choose_catalog_shared_resume(&reused).is_err());
    let inventory=lib.mixed_records(scope).unwrap();assert_eq!(inventory.len(),before.len()+1);
    drop(lib);
    let object=root.join("objects").join(&book.hash);
    std::fs::remove_file(&object).unwrap();
    let mut lib=Library::open(&root).unwrap();
    assert_eq!(lib.choose_catalog_shared_resume(&command).unwrap(),op);
    assert!(lib.choose_catalog_shared_resume(&stale).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap(),inventory);
    drop(lib);
    std::fs::write(object,text).unwrap();
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
    assert_eq!(rt.handle().choose_catalog_shared_resume(command).unwrap().wait().unwrap(),op);
    rt.shutdown().unwrap();
}

#[test]
fn shared_choice_runtime_rejects_draft_arriving_during_verified_file_phase(){
    use super::io::IoPhase;
    use crate::{history::*,mixed_journal::CatalogSharedChoice};
    use sha2::{Digest,Sha256};
    use uuid::Uuid;
    let u=Uuid::from_u128;
    let dir=tempdir().unwrap();let root=dir.path().join("live");let source=dir.path().join("book.txt");
    let text="Hello, мир!";
    std::fs::write(&source,text).unwrap();
    let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    let p=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
    let command=CatalogSharedChoice{request:u(10),edition:space.edition,anchor:anchor.id,
        intent:view.prepare_shared_choice(&view.history.choice_context(),p.id).unwrap()};
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),expected_generation:0}).unwrap();
    let before=lib.mixed_records(scope).unwrap();drop(lib);
    let (phase_tx,phase_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
    let rt=Runtime::start_inner(&root,RuntimeConfig::default(),move |phase|{
        if phase==IoPhase::Read{phase_tx.send(()).unwrap();release_rx.recv_timeout(TIMEOUT).unwrap();}
    }).unwrap();let h=rt.handle();
    let choose=h.choose_catalog_shared_resume(command).unwrap();
    phase_rx.recv_timeout(TIMEOUT).unwrap();
    let draft=h.save_fenced_checkpoint(lease,DraftWrite{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),byte_offset:9,expected_revision:0}).unwrap().wait().unwrap();
    release_tx.send(()).unwrap();assert!(choose.wait().is_err());
    assert_eq!(h.history_draft(scope,space.edition).unwrap().wait().unwrap(),Some(draft));
    assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap(),before);
    rt.shutdown().unwrap();
}
