use super::Library;
use std::{fs, path::PathBuf, process::{Command, Stdio}, thread, time::{Duration, Instant}};

#[test]
fn crash_child() {
    let Some(root) = std::env::var_os("HOMELIBRARY_TEST_CRASH_ROOT") else { return };
    let root = PathBuf::from(root);
    let mut lib = Library::open(&root).unwrap();
    let intent = lib.prepare_import(&root.join("source.txt"), "Recovered").unwrap();
    if std::env::var_os("HOMELIBRARY_TEST_PUBLISHED").is_some() {
        lib.cas.publish(intent.stage_id.as_deref().unwrap(), &intent.hash, intent.bytes).unwrap();
    }
    fs::write(root.join("ready"), b"ready").unwrap();
    loop { thread::park(); }
}

fn kill_and_recover(published: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("source.txt"), "Hello, мир!").unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "application::imports::crash_tests::crash_child", "--nocapture"])
        .env("HOMELIBRARY_TEST_CRASH_ROOT", root)
        .env_remove("HOMELIBRARY_TEST_PUBLISHED")
        .stdout(Stdio::null()).stderr(Stdio::inherit());
    if published { cmd.env("HOMELIBRARY_TEST_PUBLISHED", "1"); }
    let mut child = cmd.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !root.join("ready").exists() {
        if child.try_wait().unwrap().is_some() { panic!("child exited before durable boundary"); }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child did not reach durable boundary");
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    fs::remove_file(root.join("source.txt")).unwrap();
    let lib = Library::open(root).unwrap();
    let books = lib.list().unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(lib.read_text(&books[0].edition_id).unwrap(), "Hello, мир!");
    assert_eq!(lib.import_status().unwrap()[0].state, "completed");
    drop(lib);
    assert_eq!(Library::open(root).unwrap().list().unwrap(), books);
}

#[test]
fn kill_after_intent() { kill_and_recover(false); }

#[test]
fn kill_after_publish() { kill_and_recover(true); }
