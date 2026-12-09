use homelibrary_core::Library;
use std::fs;
use tempfile::tempdir;

#[test]
fn roundtrip_preserves_catalog_and_progress_but_changes_identity() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    fs::write(&source, "Hello, мир!").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let identity = lib.identity().unwrap();
    let book = lib.import_txt(&source).unwrap();
    let checkpoint = lib.save_checkpoint(&book.edition_id, 7, 0).unwrap();
    let report = lib.backup(&snapshot).unwrap();
    assert_eq!(report.books, 1);
    assert_eq!(Library::verify_backup(&snapshot).unwrap(), report);
    assert!(Library::open(&snapshot).is_err());
    assert!(!snapshot.join(".owner.lock").exists());
    assert_eq!(Library::verify_backup(&snapshot).unwrap(), report);
    lib.save_checkpoint(&book.edition_id, 9, 1).unwrap();
    assert_eq!(Library::restore_backup(&snapshot, &restored).unwrap(), report);
    let copy = Library::open(&restored).unwrap();
    assert_eq!(copy.list().unwrap(), vec![book.clone()]);
    assert_eq!(copy.resume(&book.edition_id).unwrap(), checkpoint);
    assert_eq!(copy.read_text(&book.edition_id).unwrap(), "Hello, мир!");
    assert_ne!(copy.identity().unwrap().origin_id, identity.origin_id);
    assert_ne!(copy.identity().unwrap().library_id, identity.library_id);
    assert_ne!(copy.identity().unwrap().profile_id, identity.profile_id);
    assert_eq!(lib.resume(&book.edition_id).unwrap().byte_offset, 9);
    assert_eq!(Library::verify_backup(&snapshot).unwrap(), report);
}

#[test]
fn refuses_existing_and_nested_destinations() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let lib = Library::open(&root).unwrap();
    assert!(lib.backup(root.join("nested")).is_err());
    lib.backup(&snapshot).unwrap();
    assert!(lib.backup(&snapshot).is_err());
    assert!(Library::restore_backup(&snapshot, &root).is_err());
    assert!(Library::restore_backup(&snapshot, snapshot.join("nested")).is_err());
    assert!(Library::verify_backup(&snapshot).is_ok());
}

#[test]
fn modified_snapshot_is_rejected_before_restore() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    fs::write(&source, "hello").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(&source).unwrap();
    lib.backup(&snapshot).unwrap();
    fs::write(snapshot.join("objects").join(book.hash), "wrong").unwrap();
    assert!(Library::verify_backup(&snapshot).is_err());
    assert!(Library::restore_backup(&snapshot, &restored).is_err());
    assert!(!restored.exists());
    assert!(lib.verify().unwrap()[0].valid);
}

#[test]
fn missing_live_asset_prevents_completed_snapshot() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let source = dir.path().join("book.txt");
    fs::write(&source, "hello").unwrap();
    let mut lib = Library::open(&root).unwrap();
    let book = lib.import_txt(&source).unwrap();
    fs::remove_file(root.join("objects").join(book.hash)).unwrap();
    assert!(lib.backup(&snapshot).is_err());
    assert!(!snapshot.join("manifest.tsv").exists());
    assert!(snapshot.join(".backup").exists());
    assert!(Library::open(&snapshot).is_err());
    assert!(!snapshot.join(".owner.lock").exists());
    assert!(Library::verify_backup(&snapshot).is_err());
    assert_eq!(lib.list().unwrap().len(), 1);
}

#[test]
fn unfinished_restore_cannot_be_opened_as_library() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".restore-incomplete"), []).unwrap();
    assert!(Library::open(dir.path()).is_err());
    assert!(!dir.path().join("library.db").exists());
}

#[test]
fn retained_staging_bytes_are_preserved() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let restored = dir.path().join("restored");
    let lib = Library::open(&root).unwrap();
    fs::write(root.join("staging").join("unknown.part"), b"retained").unwrap();
    lib.backup(&snapshot).unwrap();
    Library::restore_backup(&snapshot, &restored).unwrap();
    assert_eq!(fs::read(restored.join("staging/unknown.part")).unwrap(), b"retained");
}

#[test]
fn snapshot_with_extra_file_is_not_accepted() {
    let dir = tempdir().unwrap();
    let live = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let lib = Library::open(&live).unwrap();
    lib.backup(&snapshot).unwrap();
    fs::write(snapshot.join("library.db-wal"), b"unexpected").unwrap();
    assert!(Library::verify_backup(&snapshot).is_err());
    assert!(Library::restore_backup(&snapshot, dir.path().join("restore")).is_err());
}

#[test]
fn snapshot_symlink_is_rejected() {
    let dir = tempdir().unwrap();
    let live = dir.path().join("live");
    let snapshot = dir.path().join("snapshot");
    let lib = Library::open(&live).unwrap();
    fs::write(live.join("staging/retained"), b"data").unwrap();
    lib.backup(&snapshot).unwrap();
    fs::remove_file(snapshot.join("staging/retained")).unwrap();
    std::os::unix::fs::symlink(live.join("staging/retained"), snapshot.join("staging/retained")).unwrap();
    assert!(Library::verify_backup(&snapshot).is_err());
}
