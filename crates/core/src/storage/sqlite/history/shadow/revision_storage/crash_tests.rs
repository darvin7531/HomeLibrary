//! Physical process termination at the actual publication boundaries.
//! SIGKILL exercises process recovery, not device power-loss guarantees.
use super::*;
use crate::{
    Library,
    catalog::{CatalogEvent, CatalogFact, EntityId, EntityKind, Field, Value},
    history::{Event, OpId, Operation, PositionKind, Recommendation, RunKind, TextSpace, OP_SCHEMA},
    mixed_journal::{CatalogEnvelope, CATALOG_ENVELOPE_SCHEMA, MixedOperation, encode_mixed},
    storage::RootLock,
};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    os::unix::process::ExitStatusExt,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const CHILD_ROOT: &str = "HL_PROJECTION_TEST_ROOT";
const CHILD_BOUNDARY: &str = "HL_PROJECTION_TEST_BOUNDARY";
const READY: &str = ".projection-crash-test-ready";

fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn id(origin: u128, seq: u64) -> OpId { OpId { origin: u(origin), seq } }
fn run(scope: Scope) -> Vec<u8> {
    encode_mixed(&Operation {
        scope, id: id(99, 1), schema: OP_SCHEMA, delivery: BTreeMap::new(),
        event: Event::RunStarted {
            profile: u(1), run: u(2), kind: RunKind::Initial,
            space: TextSpace { edition: u(3), resource_hash: [1; 32], byte_len: 100 },
        },
    }.into()).unwrap()
}
fn pos(scope: Scope, offset: u64) -> Vec<u8> {
    encode_mixed(&Operation {
        scope, id: id(99, 2), schema: OP_SCHEMA, delivery: BTreeMap::new(),
        event: Event::PositionRecorded {
            run_start: id(99, 1), session: u(4), byte_offset: offset,
            kind: PositionKind::Active, supersedes: None,
        },
    }.into()).unwrap()
}
fn creation(scope: Scope, origin: u128) -> Vec<u8> {
    encode_mixed(&MixedOperation::Catalog(CatalogEnvelope {
        schema: CATALOG_ENVELOPE_SCHEMA, delivery: BTreeMap::new(),
        fact: CatalogFact {
            scope, id: id(origin, 1),
            event: CatalogEvent::Create {
                entity: EntityId { kind: EntityKind::Work, id: u(30) },
                parent: None,
                fields: BTreeMap::from([(Field::Title, Value::Text("book".into()))]),
            },
        },
    })).unwrap()
}

// Test harness subprocess only. The normal suite invocation is a no-op.
// The parent waits for a marker at the requested boundary before SIGKILL.
#[test]
fn projection_crash_child() {
    let Some(root) = std::env::var_os(CHILD_ROOT) else { return };
    let root = std::path::PathBuf::from(root);
    let boundary = std::env::var(CHILD_BOUNDARY).unwrap();
    let policy = DiskPolicy::default();
    let _owner = RootLock::acquire(&root).unwrap();
    let db = Db::open(&root.join("library.db"), true, policy).unwrap();
    let scope = db.history_scopes().unwrap().into_iter()
        .find(|entry| entry.active).unwrap().scope;
    db.rebuild_projection_revision_with(scope, &root, policy, |stage| {
        if format!("{stage:?}") == boundary {
            fs::write(root.join(READY), b"reached")?;
            loop { thread::park(); }
        }
        Ok(())
    }).unwrap();
    panic!("requested publication boundary was not reached");
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn killed_process_preserves_old_or_new_complete_revision_and_source() {
    for boundary in [
        PublicationBoundary::Written, PublicationBoundary::Synced,
        PublicationBoundary::Renamed, PublicationBoundary::DirectorySynced,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let mut lib = Library::open(root).unwrap();
        let scope = lib.init_history().unwrap();
        lib.mixed_store(scope, &[run(scope)]).unwrap();
        lib.rebuild_projection_revision(scope).unwrap();
        let old = fs::read(&path).unwrap();
        lib.mixed_store(scope, &[pos(scope, 40)]).unwrap();
        let source = lib.mixed_records(scope).unwrap();
        let new = lib.begin_shadow_replay(scope).unwrap().projection_revision().unwrap();
        assert_ne!(old, new);
        drop(lib);

        let module = module_path!().split_once("::").unwrap().1;
        let test = format!("{module}::projection_crash_child");
        let mut child = ChildGuard(Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture", "--test-threads=1"])
            .env(CHILD_ROOT, root)
            .env(CHILD_BOUNDARY, format!("{boundary:?}"))
            .spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(child.0.try_wait().unwrap().is_none(), "child exited before {boundary:?}");
            if root.join(READY).exists() { break; }
            assert!(Instant::now() < deadline, "timed out at {boundary:?}");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(Library::open(root), Err(Error::Busy)));
        child.0.kill().unwrap();
        assert_eq!(child.0.wait().unwrap().signal(), Some(9));

        let lib = Library::open(root).unwrap();
        assert_eq!(lib.mixed_records(scope).unwrap(), source);
        let before_rename = matches!(boundary, PublicationBoundary::Written | PublicationBoundary::Synced);
        assert_eq!(&fs::read(&path).unwrap(), if before_rename { &old } else { &new });
        if before_rename {
            assert!(lib.verify_projection_revision(scope).is_err());
            assert!(lib.check_projection_revision(scope).is_err());
            assert!(fs::read_dir(root).unwrap().any(|e| e.unwrap().file_name()
                .to_string_lossy().starts_with(".projection-revision-build-")));
        } else {
            assert_eq!(lib.verify_projection_revision(scope).unwrap().state(), &lib.mixed_replay(scope).unwrap());
            assert_eq!(lib.check_projection_revision(scope).unwrap(), new.len() as u64);
        }
        lib.rebuild_projection_revision(scope).unwrap();
        assert_eq!(fs::read(&path).unwrap(), new);
        assert_eq!(lib.verify_projection_revision(scope).unwrap().state(), &lib.mixed_replay(scope).unwrap());
        assert_eq!(lib.mixed_records(scope).unwrap(), source);
    }
}

// Simulate a non-cooperating SQLite writer, solely to verify the existing
// conservative stamp fence. This is not supported deployment behavior.
fn replace_position(conn: &Connection, scope: Scope, offset: u64) {
    let record = pos(scope, offset);
    let digest: [u8;32] = Sha256::digest(&record).into();
    assert_eq!(conn.execute(
        "UPDATE history_operation SET record=?1,digest=?2 WHERE library=?3 AND epoch=?4 AND origin=?5 AND seq=2",
        params![record, digest.as_slice(), scope.library.as_bytes().as_slice(),
            scope.epoch.as_bytes().as_slice(), u(99).as_bytes().as_slice()],
    ).unwrap(), 1);
}

#[test]
fn source_change_during_publication_is_detected_before_and_after_rename() {
    for boundary in [PublicationBoundary::Synced, PublicationBoundary::Renamed] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let policy = DiskPolicy::default();
        let mut lib = Library::open(root).unwrap();
        let scope = lib.init_history().unwrap();
        lib.mixed_store(scope, &[run(scope), pos(scope, 10)]).unwrap();
        lib.rebuild_projection_revision(scope).unwrap();
        let old = fs::read(&path).unwrap();
        drop(lib);

        let _owner = RootLock::acquire(root).unwrap();
        let db = Db::open(&root.join("library.db"), true, policy).unwrap();
        let external = Connection::open(root.join("library.db")).unwrap();
        replace_position(&external, scope, 20);
        let candidate = db.begin_shadow_replay(scope).unwrap().projection_revision().unwrap();
        assert_ne!(old, candidate);
        let result = db.rebuild_projection_revision_with(scope, root, policy, |stage| {
            if stage == boundary { replace_position(&external, scope, 30); }
            Ok(())
        });
        assert!(matches!(result, Err(Error::Integrity(message)) if message.contains("source changed")));
        assert_eq!(fs::read(&path).unwrap(), if boundary == PublicationBoundary::Synced { old } else { candidate });
        assert!(db.verify_projection_revision(scope, root).is_err());
        db.rebuild_projection_revision(scope, root, policy).unwrap();
        assert_eq!(db.verify_projection_revision(scope, root).unwrap().state(), &db.mixed_replay(scope).unwrap());
    }
}

#[test]
fn late_creation_collision_invalidates_saved_revision_and_resume() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::open(dir.path()).unwrap();
    let scope = lib.init_history().unwrap();
    lib.mixed_store(scope, &[run(scope), pos(scope, 40), creation(scope, 77)]).unwrap();
    lib.rebuild_projection_revision(scope).unwrap();
    let old = lib.verify_projection_revision(scope).unwrap();
    assert!(old.state().is_complete());
    assert!(matches!(old.history(id(99, 1)).unwrap().recommendation, Recommendation::Auto { .. }));
    lib.mixed_store(scope, &[creation(scope, 78)]).unwrap();
    assert!(lib.verify_projection_revision(scope).is_err());
    let reference = lib.begin_shadow_replay(scope).unwrap();
    assert!(reference.state().collision_report().is_some());
    assert!(!reference.state().is_complete());
    assert!(reference.state().catalog().is_none());
    assert_eq!(reference.history(id(99, 1)).unwrap().recommendation, Recommendation::Incomplete);
    lib.rebuild_projection_revision(scope).unwrap();
    let checked = lib.verify_projection_revision(scope).unwrap();
    assert_eq!(checked.state(), reference.state());
    assert_eq!(checked.history(id(99, 1)).unwrap().recommendation, Recommendation::Incomplete);
}

#[test]
fn missing_revision_does_not_hide_corrupt_canonical_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut lib = Library::open(root).unwrap();
    let scope = lib.init_history().unwrap();
    lib.mixed_store(scope, &[run(scope)]).unwrap();
    drop(lib);
    let external = Connection::open(root.join("library.db")).unwrap();
    assert_eq!(external.execute("UPDATE history_operation SET digest=zeroblob(32)", []).unwrap(), 1);
    drop(external);
    let lib = Library::open(root).unwrap();
    assert!(!root.join(NAME).exists());
    assert!(matches!(lib.verify_projection_revision(scope), Err(Error::Integrity(message)) if message.contains("journal record digest mismatch")));
    assert!(matches!(lib.check_projection_revision(scope), Err(Error::Integrity(message)) if message.contains("journal record digest mismatch")));
    assert!(lib.begin_shadow_replay(scope).is_err());
    assert!(lib.rebuild_projection_revision(scope).is_err());
    assert!(!root.join(NAME).exists());
}

#[test]
fn shared_verification_fence_rejects_source_change_even_if_bytes_match() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = DiskPolicy::default();
    let mut lib = Library::open(root).unwrap();
    let scope = lib.init_history().unwrap();
    lib.mixed_store(scope, &[run(scope), pos(scope, 10)]).unwrap();
    lib.rebuild_projection_revision(scope).unwrap();
    let old = fs::read(root.join(NAME)).unwrap();
    drop(lib);
    let _owner = RootLock::acquire(root).unwrap();
    let db = Db::open(&root.join("library.db"), true, policy).unwrap();
    let external = Connection::open(root.join("library.db")).unwrap();

    // Change the real source after its reference result is computed. The
    // file still matches that old snapshot exactly, but the fence must fail.
    let result = db.check_revision_with(scope, root, |source| {
        let revision = ShadowReplay::build_projection_revision(scope, source)
            .map_err(|e| invalid(&e.to_string()))?;
        assert_eq!(revision, old);
        replace_position(&external, scope, 20);
        Ok((revision.len() as u64, revision))
    });
    assert!(matches!(result, Err(Error::Integrity(message)) if message.contains("source changed during verification")));
    assert_eq!(fs::read(root.join(NAME)).unwrap(), old);
    assert!(db.check_projection_revision(scope, root).is_err());
    assert!(db.verify_projection_revision(scope, root).is_err());
    let size = db.rebuild_projection_revision(scope, root, policy).unwrap();
    assert_eq!(db.check_projection_revision(scope, root).unwrap(), size);
}
