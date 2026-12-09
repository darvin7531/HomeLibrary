use homelibrary_core::{Error, JobState, Library, Runtime, RuntimeConfig};
use std::fs;
use tempfile::tempdir;

#[test]
fn typed_commands_roundtrip_and_shutdown_drains() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    let snapshot = dir.path().join("snapshot");
    fs::write(&source,"Hello, мир!").unwrap();
    let rt = Runtime::start(&root,RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    assert!(matches!(Library::open(&root), Err(Error::Busy)));
    let book = h.import_txt(source).unwrap().wait().unwrap();
    assert_eq!(h.read_text(&book.edition_id).unwrap().wait().unwrap(),"Hello, мир!");
    let checkpoint = h.save_checkpoint(&book.edition_id,7,0).unwrap();
    // Shutdown drains accepted work even if no caller waits beforehand.
    rt.shutdown().unwrap();
    assert_eq!(checkpoint.state(),JobState::Finished);
    assert_eq!(checkpoint.wait().unwrap().revision,1);
    assert!(matches!(h.identity(),Err(Error::RuntimeClosed)));
    let rt = Runtime::start(&root,RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    assert_eq!(h.resume(&book.edition_id).unwrap().wait().unwrap().byte_offset,7);
    assert_eq!(h.backup(&snapshot).unwrap().wait().unwrap().books,1);
    rt.shutdown().unwrap();
    assert_eq!(Library::verify_backup(snapshot).unwrap().books,1);
}

#[test]
fn dropped_ticket_does_not_cancel_accepted_import() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    let source = dir.path().join("book.txt");
    fs::write(&source,"hello").unwrap();
    let rt = Runtime::start(&root,RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    drop(h.import_txt(source).unwrap());
    rt.shutdown().unwrap();
    assert_eq!(Library::open(root).unwrap().list().unwrap().len(),1);
}

#[test]
fn startup_errors_and_bad_config_are_returned() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("live");
    assert!(matches!(Runtime::start(&root,RuntimeConfig{control_capacity:0,bulk_capacity:1}),Err(Error::Invalid(_))));
    assert!(!root.exists());
    let lib = Library::open(&root).unwrap();
    assert!(matches!(Runtime::start(&root,RuntimeConfig::default()),Err(Error::Busy)));
    drop(lib);
    let rt = Runtime::start(&root,RuntimeConfig::default()).unwrap();
    rt.shutdown().unwrap();
}

#[test]
fn command_failure_does_not_stop_runtime() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    assert!(h.import_txt(dir.path().join("absent.txt")).unwrap().wait().is_err());
    let t = h.list().unwrap();
    let result = match t.try_take() {
        Ok(result) => result,
        Err(ticket) => ticket.wait(),
    };
    assert!(result.unwrap().is_empty());
    rt.shutdown().unwrap();
}
