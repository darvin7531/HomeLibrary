//! E0 standalone backup format. Trusted local paths, one exclusive root owner.
//! Hash manifest is integrity evidence, not authentication.
use crate::{BackupReport, DiskPolicy, Error, Result, storage::{budget::add_size, sqlite::Db}};
use crate::application::ports::SnapshotSource;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Path, PathBuf}};

const HEADER: &str = "HomeLibrary-E0-backup-v1";
const MANIFEST: &str = "manifest.tsv";
const BACKUP_MARKER: &str = ".backup";
type Inventory = BTreeMap<String, (u64, String)>;

fn regular(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(Error::Integrity("backup requires regular files, not links".into()));
    }
    Ok(())
}

fn directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(Error::Integrity("backup requires real directories".into()));
    }
    Ok(())
}

fn digest(path: &Path) -> Result<(u64, String)> {
    regular(path)?;
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((size, format!("{:x}", hasher.finalize())))
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn data_paths(root: &Path) -> Result<Vec<String>> {
    directory(root)?;
    regular(&root.join("library.db"))?;
    let mut paths = vec!["library.db".to_owned()];
    for dir in ["objects", "staging"] {
        directory(&root.join(dir))?;
        for entry in fs::read_dir(root.join(dir))? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| Error::Integrity("non-UTF8 backup filename".into()))?;
            if !safe_name(&name) {
                return Err(Error::Integrity("unsupported backup filename".into()));
            }
            regular(&entry.path())?;
            paths.push(format!("{dir}/{name}"));
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

fn inventory(root: &Path) -> Result<Inventory> {
    data_paths(root)?.into_iter().map(|name| Ok((name.clone(), digest(&root.join(name))?))).collect()
}

fn validate_contents(root: &Path, entries: &Inventory) -> Result<BackupReport> {
    let marker = root.join(BACKUP_MARKER);
    regular(&marker)?;
    let mut marker_bytes = Vec::new();
    File::open(marker)?.take(HEADER.len() as u64 + 1).read_to_end(&mut marker_bytes)?;
    if marker_bytes != HEADER.as_bytes() {
        return Err(Error::Integrity("invalid snapshot directory marker".into()));
    }
    // Reject WAL and other unexpected top-level contents in standalone snapshots.
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name();
        if !["library.db", "objects", "staging", MANIFEST, BACKUP_MARKER].iter().any(|n| name == std::ffi::OsStr::new(n)) {
            return Err(Error::Integrity("unexpected snapshot entry".into()));
        }
    }
    let snapshot = Db::inspect_snapshot(&root.join("library.db"))?;
    for book in &snapshot.books {
        if book.hash.len() != 64 || !book.hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(Error::Integrity("invalid catalog hash".into()));
        }
        let expected = (u64::try_from(book.bytes).map_err(|_| Error::Integrity("invalid catalog size".into()))?, book.hash.clone());
        if entries.get(&format!("objects/{}", book.hash)) != Some(&expected) {
            return Err(Error::Integrity(format!("missing or damaged catalog object {}", book.hash)));
        }
        // E0 catalog requires nonempty UTF-8 TXT, with a bounded object size.
        if expected.0 == 0 || expected.0 > 16 * 1024 * 1024 {
            return Err(Error::Integrity("unsupported E0 object size".into()));
        }
        fs::read_to_string(root.join("objects").join(&book.hash))?;
    }
    Ok(BackupReport {
        books: snapshot.books.len(), files: entries.len(),
        bytes: entries.values().try_fold(0u64, |sum, (size, _)| sum.checked_add(*size)).ok_or_else(|| Error::Integrity("backup size overflow".into()))?,
        unfinished_imports: snapshot.unfinished_imports,
        quarantined_drafts:snapshot.quarantined_drafts,
        quarantined_producers:snapshot.quarantined_producers,
    })
}

fn manifest(entries: &Inventory) -> String {
    let mut text = format!("{HEADER}\n");
    for (name, (size, hash)) in entries {
        text.push_str(&format!("{hash}\t{size}\t{name}\n"));
    }
    text
}

pub(crate) fn new_root(target: &Path, source: &Path) -> Result<PathBuf> {
    let name = target.file_name().ok_or_else(|| Error::Invalid("destination must name a new directory".into()))?;
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).canonicalize()?;
    let target = parent.join(name);
    if target.starts_with(source.canonicalize()?) {
        return Err(Error::Invalid("destination cannot be inside source".into()));
    }
    fs::create_dir(&target)?; // refuses existing paths including symlinks
    super::sync_dir(&parent)?;
    Ok(target)
}

// Capture the expected lengths and reject growth/shrink during copying.
struct CopyPlan {
    files: Vec<(String, u64)>,
    bytes: u64,
}

impl CopyPlan {
    fn collect(source: &Path, include_db: bool) -> Result<Self> {
        let mut plan = Self { files: Vec::new(), bytes: 0 };
        for name in data_paths(source)? {
            if !include_db && name == "library.db" { continue; }
            let size = fs::symlink_metadata(source.join(&name))?.len();
            plan.bytes = add_size(plan.bytes, size)?;
            plan.files.push((name, size));
        }
        Ok(plan)
    }

    fn copy(&self, source: &Path, target: &Path, policy: DiskPolicy) -> Result<()> {
        policy.check_space(target, self.bytes)?;
        for name in ["objects", "staging"] {
            fs::create_dir(target.join(name))?;
        }
        for (name, size) in &self.files {
            copy_file(&source.join(name), &target.join(name), *size, target, policy)?;
        }
        for name in ["objects", "staging"] {
            super::sync_dir(&target.join(name))?;
        }
        super::sync_dir(target)
    }
}

fn copy_file(source: &Path, target: &Path, expected: u64, volume: &Path, policy: DiskPolicy) -> Result<()> {
    regular(source)?;
    let mut input = File::open(source)?;
    if !input.metadata()?.is_file() || input.metadata()?.len() != expected {
        return Err(Error::Integrity("backup source changed before copy".into()));
    }
    policy.check_space(volume, expected)?;
    let mut output = OpenOptions::new().write(true).create_new(true).open(target)?;
    let mut buf = [0u8; 64 * 1024];
    let mut remaining = expected;
    while remaining > 0 {
        let count = remaining.min(buf.len() as u64) as usize;
        let n = input.read(&mut buf[..count])?;
        if n == 0 { return Err(Error::Integrity("backup source shrank during copy".into())); }
        policy.check_space(volume, n as u64)?;
        output.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    if input.read(&mut buf[..1])? != 0 {
        return Err(Error::Integrity("backup source grew during copy".into()));
    }
    output.sync_all()?;
    Ok(())
}

pub(crate) fn create(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy) -> Result<BackupReport> {
    prepare(db, source, target, policy)?.finish()
}

/// Captured standalone database plus the exclusive bulk-operation barrier.
/// The runtime must retain its library root lock and exclude all mutations of
/// objects/staging until finish returns. Control writes to live SQLite are OK.
pub(crate) struct PreparedBackup {
    source: PathBuf,
    target: PathBuf,
    policy: DiskPolicy,
}

pub(crate) fn prepare(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy) -> Result<PreparedBackup> {
    let target = new_root(target, source)?;
    capture(db, source, &target, policy)?;
    Ok(PreparedBackup { source: source.to_path_buf(), target, policy })
}

impl PreparedBackup {
    pub(crate) fn finish(self) -> Result<BackupReport> {
        finish_at(&self.source, &self.target, self.policy)
    }
}

// The only allowed nested destination is an application-owned migration
// snapshot directory. It is not part of the CAS/staging inventory.
pub(crate) fn before_migration(db: &impl SnapshotSource, source: &Path, from: i64, to: i64, policy: DiskPolicy) -> Result<()> {
    let source = source.canonicalize()?;
    let parent = source.join(".migration-backups");
    match fs::create_dir(&parent) {
        Ok(()) => super::sync_dir(&source)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    directory(&parent)?;
    let target = parent.join(format!("v{from}-to-v{to}-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&target)?;
    super::sync_dir(&parent)?;
    create_at(db, &source, &target, policy)?;
    // Re-read the completed on-disk manifest before allowing migration.
    verify(&target)?;
    Ok(())
}

fn create_at(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy) -> Result<BackupReport> {
    capture(db, source, target, policy)?;
    finish_at(source, target, policy)
}

fn capture(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy) -> Result<()> {
    // Permanent directory type marker: failed backups cannot be opened as
    // normal libraries, even if they already contain a valid database.
    let mut marker = OpenOptions::new().write(true).create_new(true).open(target.join(BACKUP_MARKER))?;
    marker.write_all(HEADER.as_bytes())?;
    marker.sync_all()?;
    super::sync_dir(target)?;
    // page_count includes freelist; a conservative estimate, not a bound
    // on all SQLite temporary storage.
    let estimate = add_size(db.size_estimate()?, CopyPlan::collect(source, false)?.bytes)?;
    policy.check_limit(estimate)?;
    policy.check_space(target, estimate)?;
    db.capture_database(&target.join("library.db"))?;
    super::sync_dir(target)
}

fn finish_at(source: &Path, target: &Path, policy: DiskPolicy) -> Result<BackupReport> {
    // The calling owner/runtime excludes CAS/staging mutations throughout.
    // Live checkpoint writes cannot alter the captured standalone database.
    let plan = CopyPlan::collect(source, false)?;
    let total = add_size(fs::metadata(target.join("library.db"))?.len(), plan.bytes)?;
    policy.check_limit(total)?;
    plan.copy(source, target, policy)?;
    let entries = inventory(target)?;
    let report = validate_contents(target, &entries)?;
    // Manifest published last, atomically and without overwrite.
    let mut marker = tempfile::NamedTempFile::new_in(target)?;
    let text = manifest(&entries);
    policy.check_space(target, text.len() as u64)?;
    marker.write_all(text.as_bytes())?;
    marker.as_file().sync_all()?;
    marker.persist_noclobber(target.join(MANIFEST)).map_err(|e| e.error)?;
    super::sync_dir(target)?;
    Ok(report)
}

pub(crate) fn verify(source: &Path) -> Result<BackupReport> {
    directory(source)?;
    let marker = source.join(MANIFEST);
    regular(&marker)?;
    // Generate the exact canonical manifest from actual paths; never interpret
    // paths from an untrusted manifest or traverse outside the snapshot.
    let entries = inventory(source)?;
    let expected = manifest(&entries);
    let mut actual = Vec::new();
    File::open(marker)?.take(expected.len() as u64 + 1).read_to_end(&mut actual)?;
    if actual != expected.as_bytes() {
        return Err(Error::Integrity("snapshot manifest mismatch".into()));
    }
    validate_contents(source, &entries)
}

pub(crate) fn restore(source: &Path, target: &Path, policy: DiskPolicy) -> Result<BackupReport> {
    let report = verify(source)?;
    let plan = CopyPlan::collect(source, true)?;
    policy.check_limit(plan.bytes)?;
    let target = new_root(target, source)?;
    // Marker must be durable before any library files are written.
    let marker = target.join(".restore-incomplete");
    File::create(&marker)?.sync_all()?;
    super::sync_dir(&target)?;
    plan.copy(source, &target, policy)?;
    let entries = inventory(&target)?;
    let expected = manifest(&entries);
    let mut actual = Vec::new();
    File::open(source.join(MANIFEST))?.take(expected.len() as u64 + 1).read_to_end(&mut actual)?;
    if actual != expected.as_bytes() {
        return Err(Error::Integrity("restored bytes do not match snapshot".into()));
    }
    Db::inspect_snapshot(&target.join("library.db"))?;
    policy.check_space(&target, 0)?;
    Db::reset_snapshot_identity(&target.join("library.db"))?;
    File::create(target.join(".initialized"))?.sync_all()?;
    super::sync_dir(&target)?;
    fs::remove_file(marker)?;
    super::sync_dir(&target)?;
    Ok(report)
}

#[cfg(test)]
mod capture_fault_tests {
    use super::*;
    struct FailingCapture;
    impl SnapshotSource for FailingCapture {
        fn size_estimate(&self)->Result<u64>{Ok(4096)}
        fn capture_database(&self,destination:&Path)->Result<()>{
            fs::write(destination,b"partial database")?;
            Err(Error::Io(std::io::Error::other("injected capture failure")))
        }
    }

    #[test]
    fn failed_capture_is_not_a_completed_snapshot(){
        let dir=tempfile::tempdir().unwrap();
        let source=dir.path().join("live");
        let target=dir.path().join("snapshot");
        let lib=crate::Library::open(&source).unwrap();
        let policy=DiskPolicy{min_free_bytes:0,max_payload_bytes:None};
        assert!(create(&FailingCapture,&source,&target,policy).is_err());
        assert!(target.join(BACKUP_MARKER).exists());
        assert!(target.join("library.db").exists());
        assert!(!target.join(MANIFEST).exists());
        assert!(!target.join("objects").exists());
        assert!(verify(&target).is_err());
        assert!(crate::Library::open(&target).is_err());
        assert!(lib.list().unwrap().is_empty());
    }
}
