//! Actual SIGKILL tests at SQLite publication boundaries, not power-loss proof.
use super::*;
use crate::{Library,DiskPolicy,history::{LocalHistoryCommand,PositionKind,Recommendation,ResumeReason},storage::RootLock};
use std::{fs,path::Path,os::unix::process::ExitStatusExt,process::{Child,Command},
    thread,time::{Duration,Instant}};

const TEXT:&str="Hello, мир!";
const ROOT:&str="HL_SHARED_CHOICE_CRASH_ROOT";
const BOUNDARY:&str="HL_SHARED_CHOICE_CRASH_BOUNDARY";
const READY:&str=".shared-choice-crash-ready";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}

fn fixture(root:&Path,source:&Path)->(CatalogSharedChoice,Vec<Vec<u8>>){
    fs::write(source,TEXT).unwrap();
    let mut lib=Library::open(root).unwrap();
    let book=lib.import_txt(source).unwrap();let scope=lib.init_history().unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
        resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
    lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
    lib.history_append(scope,u(7),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(8),byte_offset:9,kind:PositionKind::Active,supersedes:None})).unwrap();
    (command(&lib),lib.mixed_records(scope).unwrap())
}
fn command(lib:&Library)->CatalogSharedChoice{
    let scope=lib.history_scopes().unwrap().into_iter().find(|s|s.active).unwrap().scope;
    let state=lib.mixed_replay(scope).unwrap();
    let (anchor,edition)=state.accepted().iter().find_map(|(id,op)|match op{
        MixedOperation::History(Operation{event:Event::RunStarted{run,space,..},..})
            if *run==u(4)=>Some((*id,space.edition)),_=>None,
    }).unwrap();
    let view=lib.catalog_shared_reading_state(scope,edition,anchor).unwrap();
    let selected=view.history.candidates.iter().find(|c|c.session==u(6)).unwrap().id;
    let intent=view.prepare_shared_choice(&view.history.choice_context(),selected).unwrap();
    CatalogSharedChoice{request:u(10),edition,anchor,intent}
}

#[test]
fn shared_choice_crash_child(){
    let Some(root)=std::env::var_os(ROOT) else{return};
    let root=std::path::PathBuf::from(root);
    let boundary=std::env::var(BOUNDARY).unwrap();
    // Read through actual checked Library/file path before entering the
    // private storage transaction. No fixture state is fabricated.
    let lib=Library::open(&root).unwrap();
    let command=command(&lib);let scope=command.intent.context.scope;
    let link=lib.txt_catalog_link(scope,command.edition).unwrap().unwrap();
    let text=lib.read_catalog_txt(scope,command.edition).unwrap();drop(lib);
    let _owner=RootLock::acquire(&root).unwrap();
    let mut db=Db::open(&root.join("library.db"),true,DiskPolicy::default()).unwrap();
    db.commit_shared_choice_with(&command,&link,&text,|stage|{
        if format!("{stage:?}")==boundary{
            fs::write(root.join(READY),b"reached")?;
            loop{thread::park();}
        }
        Ok(())
    }).unwrap();
    panic!("requested shared choice boundary was not reached");
}
struct ChildGuard(Child);
impl Drop for ChildGuard{
    fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}
}

fn receipt_count(root:&Path,command:&CatalogSharedChoice)->i64{
    let db=Connection::open(root.join("library.db")).unwrap();
    let scope=command.intent.context.scope;
    db.query_row("SELECT count(*) FROM history_local_request WHERE library=?1 AND epoch=?2 AND request=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),command.request.as_bytes().as_slice()],
        |r|r.get(0)).unwrap()
}

#[test]
fn killed_shared_choice_recovers_operation_and_receipt_as_one_unit(){
    for stage in [SharedCommitBoundary::OperationInserted,SharedCommitBoundary::ReceiptInserted,SharedCommitBoundary::Committed]{
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
        let (command,before)=fixture(&root,&dir.path().join("book.txt"));
        let scope=command.intent.context.scope;
        let module=module_path!().split_once("::").unwrap().1;
        let test=format!("{module}::shared_choice_crash_child");
        let mut child=ChildGuard(Command::new(std::env::current_exe().unwrap())
            .args(["--exact",&test,"--nocapture","--test-threads=1"])
            .env(ROOT,&root).env(BOUNDARY,format!("{stage:?}")).spawn().unwrap());
        let deadline=Instant::now()+Duration::from_secs(30);
        loop{
            assert!(child.0.try_wait().unwrap().is_none(),"child exited before {stage:?}");
            if root.join(READY).exists(){break;}
            assert!(Instant::now()<deadline,"timeout at {stage:?}");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(Library::open(&root),Err(Error::Busy)));
        child.0.kill().unwrap();assert_eq!(child.0.wait().unwrap().signal(),Some(9));
        let committed=stage==SharedCommitBoundary::Committed;
        let mut lib=Library::open(&root).unwrap();
        let recovered=lib.mixed_records(scope).unwrap();
        assert_eq!(receipt_count(&root,&command),i64::from(committed));
        if committed{
            assert_eq!(recovered.len(),before.len()+1);
            let state=lib.mixed_replay(scope).unwrap();
            assert!(state.is_complete());
            assert!(matches!(lib.catalog_shared_reading_state(scope,command.edition,command.anchor)
                .unwrap().history.recommendation,Recommendation::Auto{reason:ResumeReason::ExplicitChoice,..}));
        }else{assert_eq!(recovered,before);}
        let op=lib.choose_catalog_shared_resume(&command).unwrap();
        assert_eq!(op.event,command.intent.event());
        let encoded=encode_operation(&op).unwrap();
        let after=lib.mixed_records(scope).unwrap();
        assert_eq!(after.len(),before.len()+1);assert!(after.contains(&encoded));
        assert!(before.iter().all(|record|after.contains(record)));
        if committed{assert_eq!(after,recovered);}
        assert_eq!(receipt_count(&root,&command),1);
        assert_eq!(lib.choose_catalog_shared_resume(&command).unwrap(),op);
        assert_eq!(lib.mixed_records(scope).unwrap(),after);
        assert_eq!(op.id.seq,6);
    }
}

#[test]
fn shared_choice_backup_restores_archived_evidence_and_receipt_without_promoting_identity(){
    let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
    let (command,before)=fixture(&root,&dir.path().join("book.txt"));
    let scope=command.intent.context.scope;
    let mut lib=Library::open(&root).unwrap();
    let old_identity=lib.identity().unwrap();
    let op=lib.choose_catalog_shared_resume(&command).unwrap();
    let source=lib.mixed_records(scope).unwrap();assert_eq!(source.len(),before.len()+1);
    let shared=lib.catalog_shared_reading_state(scope,command.edition,command.anchor).unwrap().history;
    lib.rebuild_journal_index(scope).unwrap();lib.rebuild_projection_revision(scope).unwrap();
    let backup=dir.path().join("backup");let restored=dir.path().join("restored");
    lib.backup(&backup).unwrap();Library::verify_backup(&backup).unwrap();
    Library::restore_backup(&backup,&restored).unwrap();
    assert!(!restored.join(".journal-index.sqlite").exists());
    assert!(!restored.join(".projection-revision.bin").exists());
    let mut copy=Library::open(&restored).unwrap();
    let identity=copy.identity().unwrap();
    assert_ne!(identity.origin_id,old_identity.origin_id);
    assert_ne!(identity.library_id,old_identity.library_id);
    assert!(copy.history_scopes().unwrap().iter().any(|entry|entry.scope==scope&&!entry.active));
    assert_eq!(copy.mixed_records(scope).unwrap(),source);
    assert_eq!(receipt_count(&restored,&command),1);
    assert_eq!(copy.mixed_replay(scope).unwrap().verified_initial(command.anchor,TEXT.as_bytes()).unwrap(),shared);
    assert!(copy.choose_catalog_shared_resume(&command).is_err());
    let new_scope=copy.init_history().unwrap();assert_ne!(new_scope,scope);
    assert!(copy.mixed_records(new_scope).unwrap().is_empty());
    assert_eq!(copy.mixed_records(scope).unwrap(),source);
    assert_eq!(lib.choose_catalog_shared_resume(&command).unwrap(),op);
}
