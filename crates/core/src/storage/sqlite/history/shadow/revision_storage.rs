//! One disposable projection revision per owned root. Atomic replacement of
//! a bounded standalone file; no second SQLite database or cross-file commit.
use super::Db;
use crate::{DiskPolicy, Error, Library, Result, history::Scope, mixed_journal::ShadowReplay};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

const NAME: &str = ".projection-revision.bin";

fn invalid(message: &str) -> Error {
    Error::Integrity(format!("derived projection revision: {message}"))
}
fn limit() -> u64 {
    ShadowReplay::MAX_PROJECTION_REVISION_BYTES as u64
}
fn regular_target(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(()),
        Ok(_) => Err(invalid("expected regular file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn stamp(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec())
}
fn read_revision(path: &Path) -> Result<Vec<u8>> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.len() > limit() {
        return Err(invalid("invalid file type or size"));
    }
    let file = File::open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || stamp(&opened) != stamp(&before) {
        return Err(invalid("file changed before read"));
    }
    let mut bytes = Vec::new();
    (&file).take(limit() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len()
        || stamp(&file.metadata()?) != stamp(&before)
        || stamp(&fs::symlink_metadata(path)?) != stamp(&before)
    {
        return Err(invalid("file changed during read"));
    }
    Ok(bytes)
}
fn expected(shadow: &ShadowReplay) -> Result<Vec<u8>> {
    shadow.projection_revision().map_err(|e| invalid(&e.to_string()))
}
fn equal_file(path: &Path, revision: &[u8]) -> Result<()> {
    if read_revision(path)?.as_slice() != revision {
        return Err(invalid("revision differs from checked source; rebuild required"));
    }
    Ok(())
}

impl Db {
    pub(crate) fn rebuild_projection_revision(
        &self, scope: Scope, root: &Path, policy: DiskPolicy,
    ) -> Result<u64> {
        let stamp = self.read_stamp()?;
        super::super::usage(&self.conn)?;
        // Always regenerate from a checked authoritative snapshot, not
        // from the existing sidecar or an old in-memory session.
        let shadow = self.begin_shadow_replay(scope)?;
        let revision = expected(&shadow)?;
        drop(shadow);
        let size = revision.len() as u64;
        policy.check_limit(size)?;
        policy.check_space(root, size)?;
        let path = root.join(NAME);
        regular_target(&path)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".projection-revision-build-").tempfile_in(root)?;
        temp.write_all(&revision)?;
        temp.as_file().sync_all()?;
        equal_file(temp.path(), &revision)?;
        if self.read_stamp()? != stamp {
            return Err(invalid("source changed before publication; retry"));
        }
        regular_target(&path)?;
        // Commit boundary: prior complete file or new complete file.
        // Errors after rename do not imply that the old file survived.
        temp.persist(&path).map_err(|e| e.error)?;
        crate::storage::sync_dir(root)?;
        equal_file(&path, &revision)?;
        if self.read_stamp()? != stamp {
            return Err(invalid("source changed during publication; rebuild required"));
        }
        Ok(size)
    }

    pub(crate) fn verify_projection_revision(
        &self, scope: Scope, root: &Path,
    ) -> Result<ShadowReplay> {
        let stamp = self.read_stamp()?;
        super::super::usage(&self.conn)?;
        // Validate source first, even if the derived file is absent. A
        // broken canonical journal is not a cache miss.
        let shadow = self.begin_shadow_replay(scope)?;
        let revision = expected(&shadow)?;
        equal_file(&root.join(NAME), &revision)?;
        if self.read_stamp()? != stamp {
            return Err(invalid("source changed during verification; retry"));
        }
        Ok(shadow)
    }
}

impl Library {
    /// Explicit diagnostic rebuild. Replaces one disposable root-wide
    /// revision; requesting a different scope does not retain both copies.
    /// No current reads, authoring, admission, backups or ACK depend on it.
    pub fn rebuild_projection_revision(&self, scope: Scope) -> Result<u64> {
        self.db.rebuild_projection_revision(scope, &self.root, self.disk_policy)
    }

    /// Verify every byte against a fresh replay of the actual checked source.
    /// Missing, stale, invalid or corrupt revision is an error. For explicit
    /// diagnostic fallback use begin_shadow_replay(scope), then optionally
    /// rebuild. There is no fast cold start or automatic recovery on open.
    pub fn verify_projection_revision(&self, scope: Scope) -> Result<ShadowReplay> {
        self.db.verify_projection_revision(scope, &self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{history::{Event, OpId, Operation, PositionKind, RunKind, TextSpace, OP_SCHEMA},
        mixed_journal::encode_mixed};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
    fn id(seq: u64) -> OpId { OpId { origin: u(99), seq } }
    fn run(scope: Scope) -> Vec<u8> {
        encode_mixed(&Operation { scope, id: id(1), schema: OP_SCHEMA, delivery: BTreeMap::new(),
            event: Event::RunStarted { profile: u(1), run: u(2), kind: RunKind::Initial,
                space: TextSpace { edition: u(3), resource_hash: [1;32], byte_len: 100 } }
        }.into()).unwrap()
    }
    fn pos(scope: Scope, offset: u64) -> Vec<u8> {
        encode_mixed(&Operation { scope, id: id(2), schema: OP_SCHEMA, delivery: BTreeMap::new(),
            event: Event::PositionRecorded { run_start: id(1), session: u(4), byte_offset: offset,
                kind: PositionKind::Active, supersedes: None }
        }.into()).unwrap()
    }

    #[test]
    fn revision_reopen_stale_corrupt_and_explicit_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let scope;
        let old;
        {
            let mut lib = Library::open(root).unwrap();
            scope = lib.init_history().unwrap();
            assert!(lib.verify_projection_revision(scope).is_err());
            lib.mixed_store(scope, &[run(scope)]).unwrap();
            let size = lib.rebuild_projection_revision(scope).unwrap();
            old = fs::read(&path).unwrap();
            assert_eq!(size, old.len() as u64);
            assert_eq!(lib.verify_projection_revision(scope).unwrap().state(), &lib.mixed_replay(scope).unwrap());
        }
        let mut lib = Library::open(root).unwrap();
        assert_eq!(lib.verify_projection_revision(scope).unwrap().state().accepted().len(), 1);
        lib.mixed_store(scope, &[pos(scope, 20)]).unwrap();
        assert!(lib.verify_projection_revision(scope).is_err());
        assert_eq!(fs::read(&path).unwrap(), old);
        assert_eq!(lib.begin_shadow_replay(scope).unwrap().state().accepted().len(), 2);
        lib.rebuild_projection_revision(scope).unwrap();
        assert_eq!(lib.verify_projection_revision(scope).unwrap().state(), &lib.mixed_replay(scope).unwrap());
        let mut corrupt = fs::read(&path).unwrap();
        corrupt[0] ^= 1;
        fs::write(&path, corrupt).unwrap();
        assert!(lib.verify_projection_revision(scope).is_err());
        lib.rebuild_projection_revision(scope).unwrap();
        assert!(lib.verify_projection_revision(scope).is_ok());
    }

    #[test]
    fn failed_budget_preserves_previous_file_and_orphan_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let scope;
        let old;
        {
            let mut lib = Library::open(root).unwrap();
            scope = lib.init_history().unwrap();
            lib.mixed_store(scope, &[run(scope)]).unwrap();
            lib.rebuild_projection_revision(scope).unwrap();
            old = fs::read(&path).unwrap();
            lib.mixed_store(scope, &[pos(scope, 30)]).unwrap();
        }
        let orphan = root.join(".projection-revision-build-interrupted");
        fs::write(&orphan, b"partial").unwrap();
        let lib = Library::open_with_disk_policy(root, DiskPolicy {
            min_free_bytes: 0, max_payload_bytes: Some(1),
        }).unwrap();
        assert!(matches!(lib.rebuild_projection_revision(scope), Err(Error::PayloadLimit { .. })));
        assert_eq!(fs::read(&path).unwrap(), old);
        assert_eq!(fs::read(&orphan).unwrap(), b"partial");
        assert!(lib.verify_projection_revision(scope).is_err());
        drop(lib);
        let lib = Library::open(root).unwrap();
        lib.rebuild_projection_revision(scope).unwrap();
        assert!(lib.verify_projection_revision(scope).is_ok());
        assert_eq!(fs::read(&orphan).unwrap(), b"partial");
    }

    #[test]
    fn revision_excluded_from_backup_and_scope_switch_replaces_slot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source");
        let backup = dir.path().join("backup");
        let restored = dir.path().join("restored");
        let mut lib = Library::open(&root).unwrap();
        let scope = lib.init_history().unwrap();
        lib.mixed_store(scope, &[run(scope)]).unwrap();
        lib.rebuild_projection_revision(scope).unwrap();
        lib.backup(&backup).unwrap();
        assert!(!backup.join(NAME).exists());
        Library::restore_backup(&backup, &restored).unwrap();
        assert!(!restored.join(NAME).exists());
        let mut copy = Library::open(&restored).unwrap();
        let new_scope = copy.init_history().unwrap();
        assert_ne!(scope, new_scope);
        copy.rebuild_projection_revision(scope).unwrap();
        assert!(copy.verify_projection_revision(scope).is_ok());
        assert!(copy.verify_projection_revision(new_scope).is_err());
        copy.rebuild_projection_revision(new_scope).unwrap();
        assert!(copy.verify_projection_revision(scope).is_err());
        assert!(copy.verify_projection_revision(new_scope).is_ok());
    }

    #[test]
    fn oversized_and_nonregular_revision_refused_without_touching_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let target = root.join("unrelated");
        let mut lib = Library::open(root).unwrap();
        let scope = lib.init_history().unwrap();
        File::create(&path).unwrap().set_len(limit() + 1).unwrap();
        assert!(lib.verify_projection_revision(scope).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(lib.verify_projection_revision(scope).is_err());
        assert!(lib.rebuild_projection_revision(scope).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        fs::remove_file(&path).unwrap();
        lib.rebuild_projection_revision(scope).unwrap();
        assert!(lib.verify_projection_revision(scope).is_ok());
    }
}
