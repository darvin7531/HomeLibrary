use super::*;
use crate::{Library,Runtime,RuntimeConfig,history::{Scope,OpId,Operation,Event,TextSpace,RunKind,PositionKind,OP_SCHEMA,encode_operation},
    storage::RootLock};
use sha2::{Sha256,Digest};
use std::{collections::BTreeMap,os::unix::{fs::symlink,process::ExitStatusExt},process::{Child,Command},
    thread,time::{Duration,Instant}};
use uuid::Uuid;
const ROOT:&str="HL_ARCHIVE_CRASH_ROOT";
const STAGE:&str="HL_ARCHIVE_CRASH_STAGE";
const READY:&str=".archive-test-ready";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(seq:u64)->OpId{OpId{origin:u(99),seq}}
fn range(scope:Scope)->ArchiveRange{ArchiveRange{scope,origin:u(99),first:1,last:2}}
fn run(scope:Scope)->Vec<u8>{
    encode_operation(&Operation{scope,id:id(1),schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::RunStarted{profile:u(1),run:u(2),kind:RunKind::Initial,
            space:TextSpace{edition:u(3),resource_hash:[4;32],byte_len:100}}}).unwrap()
}
fn pos(scope:Scope,offset:u64)->Vec<u8>{
    encode_operation(&Operation{scope,id:id(2),schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::PositionRecorded{run_start:id(1),session:u(5),byte_offset:offset,
            kind:PositionKind::Active,supersedes:None}}).unwrap()
}
fn fixture(root:&Path)->(Library,ArchiveRange){
    let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
    lib.mixed_store(scope,&[run(scope),pos(scope,10)]).unwrap();
    (lib,range(scope))
}
#[test]
fn publication_is_exact_idempotent_and_never_replaces_corrupt_or_symlink_target(){
    let dir=tempfile::tempdir().unwrap();let root=dir.path();
    let (lib,range)=fixture(root);let target=path(root,range);
    let source=lib.mixed_records(range.scope).unwrap();
    let expected=lib.build_archive_segment(range).unwrap();
    assert!(lib.check_published_archive_segment(range).is_err());
    let manifest=lib.publish_archive_segment(range).unwrap();
    assert_eq!(fs::read(&target).unwrap(),expected);
    let ino=fs::metadata(&target).unwrap().ino();
    assert_eq!(lib.publish_archive_segment(range).unwrap(),manifest);
    assert_eq!(fs::metadata(&target).unwrap().ino(),ino);
    let forged=crate::mixed_journal::encode_archive_segment(range,&[run(range.scope),pos(range.scope,20)]).unwrap();
    fs::write(&target,&forged).unwrap();
    assert!(lib.publish_archive_segment(range).is_err());
    assert!(lib.check_published_archive_segment(range).is_err());
    assert_eq!(fs::read(&target).unwrap(),forged);
    fs::remove_file(&target).unwrap();
    let elsewhere=root.join("other");fs::write(&elsewhere,&expected).unwrap();
    symlink(&elsewhere,&target).unwrap();
    assert!(lib.publish_archive_segment(range).is_err());
    assert!(lib.check_published_archive_segment(range).is_err());
    assert_eq!(fs::read(&elsewhere).unwrap(),expected);
    fs::remove_file(&target).unwrap();
    assert_eq!(lib.publish_archive_segment(range).unwrap(),manifest);
    assert_eq!(lib.mixed_records(range.scope).unwrap(),source);
    drop(lib);
    let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    assert_eq!(h.check_published_archive_segment(range).unwrap().wait().unwrap(),manifest);
    assert_eq!(h.publish_archive_segment(range).unwrap().wait().unwrap(),manifest);
    rt.shutdown().unwrap();
}
#[test]
fn export_budget_refuses_new_publication_and_preserves_backup_contract(){
    let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
    let (lib,range)=fixture(&root);
    let source=lib.mixed_records(range.scope).unwrap();
    for i in 0..MAX_FILES{fs::write(root.join(format!("{TEMP_PREFIX}{i}")),b"orphan").unwrap();}
    assert!(lib.publish_archive_segment(range).is_err());
    assert!(!path(&root,range).exists());
    fs::remove_file(root.join(format!("{TEMP_PREFIX}0"))).unwrap();
    let manifest=lib.publish_archive_segment(range).unwrap();
    assert_eq!(lib.publish_archive_segment(range).unwrap(),manifest);
    assert!(lib.publish_archive_segment(ArchiveRange{last:1,..range}).is_err());
    let backup=dir.path().join("backup");let restored=dir.path().join("restored");
    lib.backup(&backup).unwrap();Library::verify_backup(&backup).unwrap();
    assert!(!path(&backup,range).exists());
    Library::restore_backup(&backup,&restored).unwrap();
    let copy=Library::open(&restored).unwrap();
    assert!(!path(&restored,range).exists());
    assert_eq!(copy.mixed_records(range.scope).unwrap(),source);
    assert_eq!(copy.publish_archive_segment(range).unwrap(),manifest);
    assert_eq!(lib.mixed_records(range.scope).unwrap(),source);
}
#[test]
fn archive_crash_child(){
    let Some(root)=std::env::var_os(ROOT) else{return};
    let root=PathBuf::from(root);let stage=std::env::var(STAGE).unwrap();
    let policy=DiskPolicy::default();let _lock=RootLock::acquire(&root).unwrap();
    let db=Db::open(&root.join("library.db"),true,policy).unwrap();
    let scope=db.history_scopes().unwrap().into_iter().find(|s|s.active).unwrap().scope;
    db.publish_archive_segment_with(range(scope),&root,policy,|boundary|{
        if format!("{boundary:?}")==stage{
            fs::write(root.join(READY),b"reached")?;
            loop{thread::park();}
        }
        Ok(())
    }).unwrap();
    panic!("boundary was not reached");
}
struct ChildGuard(Child);
impl Drop for ChildGuard{
    fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}
}
#[test]
fn killed_archive_publisher_leaves_no_final_file_or_exact_sealed_copy(){
    for stage in [Boundary::Written,Boundary::Synced,Boundary::Published,Boundary::DirectorySynced]{
        let dir=tempfile::tempdir().unwrap();let root=dir.path();
        let (lib,range)=fixture(root);let target=path(root,range);
        let source=lib.mixed_records(range.scope).unwrap();
        let bytes=lib.build_archive_segment(range).unwrap();drop(lib);
        let module=module_path!().split_once("::").unwrap().1;
        let test=format!("{module}::archive_crash_child");
        let mut child=ChildGuard(Command::new(std::env::current_exe().unwrap())
            .args(["--exact",&test,"--nocapture","--test-threads=1"])
            .env(ROOT,root).env(STAGE,format!("{stage:?}")).spawn().unwrap());
        let deadline=Instant::now()+Duration::from_secs(30);
        loop{
            assert!(child.0.try_wait().unwrap().is_none(),"child exited at {stage:?}");
            if root.join(READY).exists(){break;}
            assert!(Instant::now()<deadline,"timeout at {stage:?}");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(Library::open(root),Err(Error::Busy)));
        child.0.kill().unwrap();assert_eq!(child.0.wait().unwrap().signal(),Some(9));
        let lib=Library::open(root).unwrap();
        assert_eq!(lib.mixed_records(range.scope).unwrap(),source);
        if matches!(stage,Boundary::Written|Boundary::Synced){
            assert!(!target.exists());
            assert!(lib.check_published_archive_segment(range).is_err());
            assert!(fs::read_dir(root).unwrap().any(|e|e.unwrap().file_name().to_string_lossy().starts_with(TEMP_PREFIX)));
        }else{
            assert_eq!(fs::read(&target).unwrap(),bytes);
            lib.check_published_archive_segment(range).unwrap();
        }
        let manifest=lib.publish_archive_segment(range).unwrap();
        assert_eq!(lib.check_published_archive_segment(range).unwrap(),manifest);
        assert_eq!(fs::read(&target).unwrap(),bytes);
        assert_eq!(lib.mixed_records(range.scope).unwrap(),source);
    }
}
#[test]
fn same_count_source_change_refuses_publication_or_marks_copy_stale(){
    for stage in [Boundary::Synced,Boundary::Published]{
        let dir=tempfile::tempdir().unwrap();let root=dir.path();
        let (lib,range)=fixture(root);let bytes=lib.build_archive_segment(range).unwrap();drop(lib);
        let policy=DiskPolicy::default();let _lock=RootLock::acquire(root).unwrap();
        let db=Db::open(&root.join("library.db"),true,policy).unwrap();
        let external=rusqlite::Connection::open(root.join("library.db")).unwrap();
        let changed=pos(range.scope,20);let digest:[u8;32]=Sha256::digest(&changed).into();
        let result=db.publish_archive_segment_with(range,root,policy,|boundary|{
            if boundary==stage{
                assert_eq!(external.execute("UPDATE history_operation SET record=?1,digest=?2 WHERE seq=2",
                    rusqlite::params![changed,digest.as_slice()]).unwrap(),1);
            }
            Ok(())
        });
        assert!(matches!(result,Err(Error::Integrity(message)) if message.contains("source changed")));
        let target=path(root,range);
        if stage==Boundary::Synced{
            assert!(!target.exists());
            db.publish_archive_segment(range,root,policy).unwrap();
            assert_ne!(fs::read(&target).unwrap(),bytes);
        }else{
            assert_eq!(fs::read(&target).unwrap(),bytes);
            assert!(db.check_published_archive_segment(range,root).is_err());
            assert!(db.publish_archive_segment(range,root,policy).is_err());
            assert_eq!(fs::read(&target).unwrap(),bytes);
        }
    }
}
