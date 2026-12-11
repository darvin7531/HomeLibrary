//! E0 standalone backup format. Trusted local paths, one exclusive root owner.
//! Hash manifest is integrity evidence, not authentication.
use crate::{BackupReport, DiskPolicy, Error, Result, storage::{budget::add_size, sqlite::Db}};
use crate::application::ports::SnapshotSource;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Path, PathBuf}};

const HEADER: &str = "HomeLibrary-E0-backup-v1";
const MEDIA_HEADER: &str = "HomeLibrary-local-media-backup-v2";
use super::backup_media;

#[derive(Clone,Copy,PartialEq,Eq)]
enum Format{E0,Media}
impl Format{
 fn header(self)->&'static str{match self{Self::E0=>HEADER,Self::Media=>MEDIA_HEADER}}
 fn read(root:&Path)->Result<Self>{
  let path=root.join(BACKUP_MARKER);regular(&path)?;
  let mut raw=Vec::new();File::open(path)?.take(128).read_to_end(&mut raw)?;
  if raw==HEADER.as_bytes(){Ok(Self::E0)}else if raw==MEDIA_HEADER.as_bytes(){Ok(Self::Media)}else{Err(Error::Integrity("invalid snapshot directory marker".into()))}
 }
 fn for_source(root:&Path)->Result<Self>{
  if root.join(backup_media::DB).try_exists()?{Ok(Self::Media)}else{Ok(Self::E0)}
 }
 fn dirs(self)->&'static [&'static str]{match self{Self::E0=>&["objects","staging"],Self::Media=>&["objects","staging","media","media/objects"]}}
}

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

fn data_paths(root: &Path,format:Format) -> Result<Vec<String>> {
    directory(root)?;
    regular(&root.join("library.db"))?;
    let mut paths = vec!["library.db".to_owned()];
    if format==Format::Media{
        regular(&root.join(backup_media::DB))?;paths.push(backup_media::DB.to_owned());
        directory(&root.join("media"))?;
    }
    for dir in ["objects","staging","media/objects"] {
        if dir=="media/objects"&&format==Format::E0{continue;}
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

fn inventory(root: &Path,format:Format) -> Result<Inventory> {
    data_paths(root,format)?.into_iter().map(|name| Ok((name.clone(), digest(&root.join(name))?))).collect()
}

fn validate_contents(root: &Path, entries: &Inventory,format:Format) -> Result<BackupReport> {
    if Format::read(root)?!=format{return Err(Error::Integrity("snapshot format changed".into()));}
    // Reject WAL and other unexpected top-level contents in standalone snapshots.
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name();
        let allowed=["library.db","objects","staging",MANIFEST,BACKUP_MARKER].iter().any(|n|name==std::ffi::OsStr::new(n))
          ||format==Format::Media&&(name==backup_media::DB||name=="media");
        if !allowed {
            return Err(Error::Integrity("unexpected snapshot entry".into()));
        }
    }
    if format==Format::Media{
        for entry in fs::read_dir(root.join("media"))?{
            if entry?.file_name()!="objects"{return Err(Error::Integrity("unexpected media snapshot entry".into()));}
        }
        backup_media::validate(&root.join(backup_media::DB),entries)?;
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

fn manifest(entries: &Inventory,format:Format) -> String {
    let mut text = format!("{}\n",format.header());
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
    format:Format,
}

impl CopyPlan {
    fn collect(source: &Path, include_db: bool,format:Format) -> Result<Self> {
        let mut plan = Self { files: Vec::new(), bytes: 0,format };
        for name in data_paths(source,format)? {
            if !include_db && (name=="library.db"||name==backup_media::DB) { continue; }
            let size = fs::symlink_metadata(source.join(&name))?.len();
            plan.bytes = add_size(plan.bytes, size)?;
            plan.files.push((name, size));
        }
        Ok(plan)
    }

    fn copy(&self, source: &Path, target: &Path, policy: DiskPolicy) -> Result<()> {
        policy.check_space(target, self.bytes)?;
        for name in self.format.dirs() {
            fs::create_dir(target.join(name))?;
        }
        for (name, size) in &self.files {
            copy_file(&source.join(name), &target.join(name), *size, target, policy)?;
        }
        for name in self.format.dirs().iter().rev() {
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
    format:Format,
}

pub(crate) fn prepare(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy) -> Result<PreparedBackup> {
    let format=Format::for_source(source)?;
    let target = new_root(target, source)?;
    capture(db, source, &target, policy,format)?;
    Ok(PreparedBackup { source: source.to_path_buf(), target, policy,format })
}

impl PreparedBackup {
    pub(crate) fn finish(self) -> Result<BackupReport> {
        finish_at(&self.source, &self.target, self.policy,self.format)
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
    // Migration snapshots must not silently omit generic media. Until the
    // main-schema migration path can validate media/archives, refuse instead.
    if Format::for_source(source)?==Format::Media{return Err(Error::Invalid("complete media migration backup required".into()));}
    capture(db, source, target, policy,Format::E0)?;
    finish_at(source, target, policy,Format::E0)
}

fn capture(db: &impl SnapshotSource, source: &Path, target: &Path, policy: DiskPolicy,format:Format) -> Result<()> {
    // Permanent directory type marker: failed backups cannot be opened as
    // normal libraries, even if they already contain a valid database.
    let mut marker = OpenOptions::new().write(true).create_new(true).open(target.join(BACKUP_MARKER))?;
    marker.write_all(format.header().as_bytes())?;
    marker.sync_all()?;
    super::sync_dir(target)?;
    // page_count includes freelist; a conservative estimate, not a bound
    // on all SQLite temporary storage.
    let mut estimate=add_size(db.size_estimate()?,CopyPlan::collect(source,false,format)?.bytes)?;
    if format==Format::Media{estimate=add_size(estimate,backup_media::estimate(&source.join(backup_media::DB))?)?;}
    policy.check_limit(estimate)?;
    policy.check_space(target, estimate)?;
    db.capture_database(&target.join("library.db"))?;
    // Both SQLite captures happen on the Runtime owner before dispatching
    // the immutable file-copy phase. No control mutation between captures.
    if format==Format::Media{backup_media::capture(&source.join(backup_media::DB),&target.join(backup_media::DB))?;}
    super::sync_dir(target)
}

fn finish_at(source: &Path, target: &Path, policy: DiskPolicy,format:Format) -> Result<BackupReport> {
    // The calling owner/runtime excludes CAS/staging mutations throughout.
    // Live checkpoint writes cannot alter the captured standalone database.
    let plan = CopyPlan::collect(source,false,format)?;
    let mut total=add_size(fs::metadata(target.join("library.db"))?.len(),plan.bytes)?;
    if format==Format::Media{total=add_size(total,fs::metadata(target.join(backup_media::DB))?.len())?;}
    policy.check_limit(total)?;
    plan.copy(source, target, policy)?;
    let entries = inventory(target,format)?;
    let report = validate_contents(target,&entries,format)?;
    // Manifest published last, atomically and without overwrite.
    let mut marker = tempfile::NamedTempFile::new_in(target)?;
    let text = manifest(&entries,format);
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
    let format=Format::read(source)?;
    let entries = inventory(source,format)?;
    let expected = manifest(&entries,format);
    let mut actual = Vec::new();
    File::open(marker)?.take(expected.len() as u64 + 1).read_to_end(&mut actual)?;
    if actual != expected.as_bytes() {
        return Err(Error::Integrity("snapshot manifest mismatch".into()));
    }
    validate_contents(source,&entries,format)
}

pub(crate) fn restore(source: &Path, target: &Path, policy: DiskPolicy) -> Result<BackupReport> {
    let report = verify(source)?;
    let format=Format::read(source)?;
    let plan = CopyPlan::collect(source,true,format)?;
    policy.check_limit(plan.bytes)?;
    let target = new_root(target, source)?;
    // Marker must be durable before any library files are written.
    let marker = target.join(".restore-incomplete");
    File::create(&marker)?.sync_all()?;
    super::sync_dir(&target)?;
    plan.copy(source, &target, policy)?;
    let entries = inventory(&target,format)?;
    let expected = manifest(&entries,format);
    let mut actual = Vec::new();
    File::open(source.join(MANIFEST))?.take(expected.len() as u64 + 1).read_to_end(&mut actual)?;
    if actual != expected.as_bytes() {
        return Err(Error::Integrity("restored bytes do not match snapshot".into()));
    }
    Db::inspect_snapshot(&target.join("library.db"))?;
    if format==Format::Media{backup_media::validate(&target.join(backup_media::DB),&entries)?;}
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
