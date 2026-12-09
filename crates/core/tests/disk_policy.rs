use homelibrary_core::{DiskPolicy, Error, Library, Runtime, RuntimeConfig};
use std::fs;
use tempfile::tempdir;

fn limit(bytes: u64) -> DiskPolicy {
    DiskPolicy { min_free_bytes: 0, max_payload_bytes: Some(bytes) }
}

#[test]
fn import_rejected_before_stage_and_retry_succeeds() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    fs::write(&source, "hello").unwrap();
    let mut lib = Library::open_with_disk_policy(&root, limit(4)).unwrap();
    assert!(matches!(lib.import_txt(&source), Err(Error::PayloadLimit { requested: 5, limit: 4 })));
    assert!(lib.list().unwrap().is_empty());
    assert!(lib.import_status().unwrap().is_empty());
    assert_eq!(fs::read_dir(root.join("staging")).unwrap().count(), 0);
    drop(lib);
    let mut lib = Library::open_with_disk_policy(&root, limit(5)).unwrap();
    assert_eq!(lib.import_txt(&source).unwrap().bytes, 5);
    assert_eq!(fs::read_to_string(source).unwrap(), "hello");
}

#[test]
fn free_space_guard_refuses_without_filling_disk() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    fs::write(&source, "hello").unwrap();
    let policy = DiskPolicy { min_free_bytes: u64::MAX, max_payload_bytes: None };
    let rt = Runtime::start_with_disk_policy(&root, RuntimeConfig::default(), policy).unwrap();
    let h = rt.handle();
    assert!(matches!(h.import_txt(&source).unwrap().wait(), Err(Error::StorageFull { .. })));
    assert!(h.list().unwrap().wait().unwrap().is_empty());
    assert!(h.import_status().unwrap().wait().unwrap().is_empty());
    rt.shutdown().unwrap();
    let mut lib = Library::open(&root).unwrap();
    assert_eq!(lib.import_txt(&source).unwrap().bytes, 5);
}

#[test]
fn backup_limit_keeps_prior_snapshot_and_live_checkpoint() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let first = dir.path().join("first");
    let denied = dir.path().join("denied");
    fs::write(&source, "hello").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(source).unwrap();
    let cp = lib.save_checkpoint(&book.edition_id, 3, 0).unwrap();
    let report = lib.backup(&first).unwrap();
    drop(lib);
    let lib = Library::open_with_disk_policy(&root, limit(1)).unwrap();
    assert!(matches!(lib.backup(&denied), Err(Error::PayloadLimit { .. })));
    assert!(!denied.join("manifest.tsv").exists());
    assert!(Library::open(&denied).is_err());
    assert_eq!(lib.resume(&book.edition_id).unwrap(), cp);
    assert_eq!(Library::verify_backup(&first).unwrap(), report);
    assert!(lib.verify().unwrap()[0].valid);
    drop(lib);
    let lib = Library::open(&root).unwrap();
    assert!(lib.backup(dir.path().join("retry")).is_ok());
}

#[test]
fn restore_limit_rejects_before_destination_creation() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    let lib = Library::open(&root).unwrap();
    let report = lib.backup(&snapshot).unwrap();
    assert!(matches!(Library::restore_backup_with_disk_policy(&snapshot, &restored, limit(report.bytes - 1)), Err(Error::PayloadLimit { .. })));
    assert!(!restored.exists());
    assert_eq!(Library::restore_backup_with_disk_policy(&snapshot, &restored, limit(report.bytes)).unwrap(), report);
    assert_eq!(Library::verify_backup(&snapshot).unwrap(), report);
}
