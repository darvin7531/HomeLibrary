use super::{Runtime, RuntimeConfig, JobState, io::IoPhase};
use crate::{Error, Library};
use std::{fs, sync::mpsc, time::Duration};
use tempfile::tempdir;

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn backup_copy_allows_progress_and_retains_captured_checkpoint() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let second = dir.path().join("second.txt");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    fs::write(&source, "Hello, мир!").unwrap();
    fs::write(&second, "New book").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(source).unwrap();
    let saved = lib.save_checkpoint(&book.edition_id, 7, 0).unwrap();
    drop(lib);

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig { control_capacity: 1, bulk_capacity: 1 }, move |phase| {
        if phase == IoPhase::BackupCopy {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
        }
    }).unwrap();
    let h = rt.handle();
    let backup = h.backup(&snapshot).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(backup.state(), JobState::Running);
    assert!(snapshot.join("library.db").exists());
    assert!(!snapshot.join("manifest.tsv").exists());
    assert!(Library::verify_backup(&snapshot).is_err());
    assert!(matches!(Library::open(&root), Err(Error::Busy)));

    let import = h.import_txt(second).unwrap();
    assert_eq!(import.state(), JobState::Queued);
    assert!(matches!(h.verify(), Err(Error::QueueFull("bulk"))));
    let cp = h.save_checkpoint(&book.edition_id, 9, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(cp.wait()); });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap().unwrap().revision, 2);
    assert_eq!(import.state(), JobState::Queued);

    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    assert_eq!(backup.wait().unwrap().books, 1);
    assert_eq!(import.wait().unwrap().title, "second");
    assert_eq!(Library::verify_backup(&snapshot).unwrap().books, 1);
    Library::restore_backup(&snapshot, &restored).unwrap();
    let copy = Library::open(restored).unwrap();
    assert_eq!(copy.list().unwrap(), vec![book.clone()]);
    assert_eq!(copy.resume(&book.edition_id).unwrap(), saved);
    let live = Library::open(root).unwrap();
    assert_eq!(live.list().unwrap().len(), 2);
    assert_eq!(live.resume(&book.edition_id).unwrap().byte_offset, 9);
}

#[test]
fn backup_file_failure_leaves_incomplete_snapshot_and_owner_usable() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let snapshot = dir.path().join("snapshot");
    fs::write(&source, "hello").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(&source).unwrap();
    drop(lib);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig::default(), move |phase| {
        if phase == IoPhase::BackupCopy {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
        }
    }).unwrap();
    let h = rt.handle();
    let backup = h.backup(&snapshot).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    // Simulated external loss of a source object after the DB capture.
    fs::remove_file(root.join("objects").join(&book.hash)).unwrap();
    release_tx.send(()).unwrap();
    assert!(backup.wait().is_err());
    assert!(!snapshot.join("manifest.tsv").exists());
    assert!(Library::open(&snapshot).is_err());
    assert!(Library::verify_backup(&snapshot).is_err());
    assert_eq!(h.list().unwrap().wait().unwrap(), vec![book.clone()]);
    assert!(!h.verify().unwrap().wait().unwrap()[0].valid);
    assert_eq!(h.import_txt(source).unwrap().wait().unwrap(), book);
    rt.shutdown().unwrap();
    assert!(Library::open(root).unwrap().verify().unwrap()[0].valid);
}

#[test]
fn backup_worker_panic_retains_incomplete_snapshot_and_releases_lock() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let rt = Runtime::start_inner(&root, RuntimeConfig::default(), move |phase| {
        if phase == IoPhase::BackupCopy {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            panic!("test backup file worker failure");
        }
    }).unwrap();
    let h = rt.handle();
    let backup = h.backup(&snapshot).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let queued = h.verify().unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(rt.shutdown(), Err(Error::WorkerStopped)));
    assert!(matches!(backup.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(queued.wait(), Err(Error::WorkerStopped)));
    assert!(snapshot.join(".backup").exists());
    assert!(!snapshot.join("manifest.tsv").exists());
    assert!(Library::open(&snapshot).is_err());
    assert!(Library::open(root).is_ok());
}
