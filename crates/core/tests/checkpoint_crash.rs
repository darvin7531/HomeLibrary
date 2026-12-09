use homelibrary_core::{Checkpoint, Library, Runtime, RuntimeConfig};
use std::{fs, path::PathBuf, process::{Command, Stdio}, thread, time::{Duration, Instant}};
use tempfile::tempdir;

#[test]
fn checkpoint_crash_child() {
    let Some(root)=std::env::var_os("HOMELIBRARY_CHECKPOINT_CRASH_ROOT") else { return };
    let root=PathBuf::from(root);
    let id=std::env::var("HOMELIBRARY_CHECKPOINT_CRASH_ID").unwrap();
    if std::env::var_os("HOMELIBRARY_CHECKPOINT_COMMITTED").is_some() {
        // The real runtime public API has acknowledged a committed checkpoint.
        let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();
        let cp=rt.handle().save_checkpoint(&id,5,1).unwrap().wait().unwrap();
        assert_eq!(cp,Checkpoint { byte_offset:5,revision:2 });
        fs::write(root.join("checkpoint-ready"),b"committed").unwrap();
        loop { thread::park(); }
    } else {
        // Deliberately leave a real SQLite transaction uncommitted. This
        // tests storage rollback, not a production hook inside Library::save.
        let mut db=rusqlite::Connection::open(root.join("library.db")).unwrap();
        db.pragma_update(None,"synchronous","FULL").unwrap();
        db.pragma_update(None,"cache_size",5).unwrap();
        let tx=db.transaction().unwrap();
        assert_eq!(tx.execute("UPDATE checkpoint SET byte_offset=5,revision=2 WHERE edition_id=?1 AND revision=1",[&id]).unwrap(),1);
        fs::write(root.join("checkpoint-ready"),b"uncommitted").unwrap();
        loop { thread::park(); }
    }
}

fn kill_at_checkpoint(committed:bool) {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let source=dir.path().join("book.txt");
    fs::write(&source,"hello world").unwrap();
    let mut lib=Library::open(&root).unwrap();
    let book=lib.import_txt(&source).unwrap();
    let saved=lib.save_checkpoint(&book.edition_id,3,0).unwrap();
    drop(lib);
    let mut cmd=Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact","checkpoint_crash_child","--nocapture"])
        .env("HOMELIBRARY_CHECKPOINT_CRASH_ROOT",&root)
        .env("HOMELIBRARY_CHECKPOINT_CRASH_ID",&book.edition_id)
        .env_remove("HOMELIBRARY_CHECKPOINT_COMMITTED")
        .stdout(Stdio::null()).stderr(Stdio::inherit());
    if committed {cmd.env("HOMELIBRARY_CHECKPOINT_COMMITTED","1");}
    let mut child=cmd.spawn().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !root.join("checkpoint-ready").exists() {
        if child.try_wait().unwrap().is_some(){panic!("checkpoint child exited before boundary");}
        if Instant::now()>=deadline{
            let _=child.kill();
            let _=child.wait();
            panic!("checkpoint child timeout");
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    let mut lib=Library::open(&root).unwrap();
    let expected=if committed {Checkpoint{byte_offset:5,revision:2}} else {saved};
    assert_eq!(lib.resume(&book.edition_id).unwrap(),expected);
    assert_eq!(lib.list().unwrap(),vec![book.clone()]);
    assert!(lib.verify().unwrap()[0].valid);
    assert_eq!(lib.save_checkpoint(&book.edition_id,7,expected.revision).unwrap().revision,expected.revision+1);
}

#[test]
fn acknowledged_checkpoint_survives_process_kill(){kill_at_checkpoint(true);}

#[test]
fn uncommitted_sqlite_checkpoint_rolls_back_after_process_kill(){kill_at_checkpoint(false);}

// Retain the pre-existing UTF-8 synchronous API and transaction tests.
#[test]
fn checkpoint_child() {
    let Some(root) = std::env::var_os("HOMELIBRARY_CHECKPOINT_ROOT") else { return };
    let root = PathBuf::from(root);
    let id = std::env::var("HOMELIBRARY_CHECKPOINT_ID").unwrap();
    if std::env::var_os("HOMELIBRARY_CHECKPOINT_COMMIT").is_some() {
        let mut library = Library::open(&root).unwrap();
        library.save_checkpoint(&id, 9, 1).unwrap();
        fs::write(root.join("ready"), b"committed").unwrap();
        loop { thread::park(); }
    } else {
        // Test the actual SQLite transaction boundary without a production fault hook.
        // No other library owner is running in this isolated fixture.
        let mut conn = rusqlite::Connection::open(root.join("library.db")).unwrap();
        conn.pragma_update(None,"synchronous","FULL").unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE checkpoint SET byte_offset=9,revision=2 WHERE edition_id=?1",[&id]).unwrap();
        fs::write(root.join("ready"), b"uncommitted").unwrap();
        loop { thread::park(); }
    }
}

fn kill_checkpoint(committed: bool) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source.txt");
    fs::write(&source,"Hello, мир!").unwrap();
    let mut lib = Library::open(root).unwrap();
    let book = lib.import_txt(&source).unwrap();
    lib.save_checkpoint(&book.edition_id,7,0).unwrap();
    drop(lib);
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact","checkpoint_child","--nocapture"])
        .env("HOMELIBRARY_CHECKPOINT_ROOT",root)
        .env("HOMELIBRARY_CHECKPOINT_ID",&book.edition_id)
        .env_remove("HOMELIBRARY_CHECKPOINT_COMMIT")
        .stdout(Stdio::null()).stderr(Stdio::inherit());
    if committed { cmd.env("HOMELIBRARY_CHECKPOINT_COMMIT","1"); }
    let mut child = cmd.spawn().unwrap();
    let deadline = Instant::now()+Duration::from_secs(15);
    while !root.join("ready").exists() {
        if child.try_wait().unwrap().is_some() { panic!("child exited before checkpoint boundary"); }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child timeout");
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    let lib = Library::open(root).unwrap();
    let cp = lib.resume(&book.edition_id).unwrap();
    assert_eq!((cp.byte_offset,cp.revision), if committed {(9,2)} else {(7,1)});
    assert!(lib.verify().unwrap()[0].valid);
}

#[test]
fn committed_checkpoint_survives_kill() { kill_checkpoint(true); }

#[test]
fn uncommitted_checkpoint_is_rolled_back() { kill_checkpoint(false); }
