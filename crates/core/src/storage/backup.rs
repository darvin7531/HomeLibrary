//! E0 standalone backup format. Trusted local paths, one exclusive root owner.
//! Hash manifest is integrity evidence, not authentication.
use crate::{BackupReport, DiskPolicy, Error, Result, storage::{budget::add_size, sqlite::Db}};
use crate::application::ports::SnapshotSource;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Path, PathBuf}};

const HEADER: &str = "HomeLibrary-E0-backup-v1";
const MEDIA_HEADER: &str = "HomeLibrary-local-media-backup-v2";
const ARCHIVE_HEADER: &str = "HomeLibrary-archive-media-backup-v3";
use super::backup_media;

#[derive(Clone,Copy,PartialEq,Eq)]
enum Format{E0,Media,Archive}
impl Format{
 fn header(self)->&'static str{match self{Self::E0=>HEADER,Self::Media=>MEDIA_HEADER,Self::Archive=>ARCHIVE_HEADER}}
 fn has_media(self)->bool{self!=Self::E0}
 fn read(root:&Path)->Result<Self>{
  let path=root.join(BACKUP_MARKER);regular(&path)?;
  let mut raw=Vec::new();File::open(path)?.take(128).read_to_end(&mut raw)?;
  if raw==HEADER.as_bytes(){Ok(Self::E0)}else if raw==MEDIA_HEADER.as_bytes(){Ok(Self::Media)}else if raw==ARCHIVE_HEADER.as_bytes(){Ok(Self::Archive)}else{Err(Error::Integrity("invalid snapshot directory marker".into()))}
 }
 fn for_source(root:&Path)->Result<Self>{
  let db=root.join(backup_media::DB);
  if !db.try_exists()?{return Ok(Self::E0);}
  if backup_media::contains_archives(&db)?{Ok(Self::Archive)}else{Ok(Self::Media)}
 }
 fn dirs(self)->&'static [&'static str]{match self{Self::E0=>&["objects","staging"],Self::Media|Self::Archive=>&["objects","staging","media","media/objects"]}}
}

const MANIFEST: &str = "manifest.tsv";
const BACKUP_MARKER: &str = ".backup";

pub(crate) fn txt_series_only(root:&Path)->Result<bool>{
 backup_media::txt_series_only(&root.join(backup_media::DB))
}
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
    if format.has_media(){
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
          ||format.has_media()&&(name==backup_media::DB||name=="media");
        if !allowed {
            return Err(Error::Integrity("unexpected snapshot entry".into()));
        }
    }
    if format.has_media(){
        for entry in fs::read_dir(root.join("media"))?{
            if entry?.file_name()!="objects"{return Err(Error::Integrity("unexpected media snapshot entry".into()));}
        }
    }
    let snapshot = Db::inspect_snapshot(&root.join("library.db"))?;
    if format.has_media(){backup_media::validate(&root.join(backup_media::DB),entries,&snapshot.books,format==Format::Archive)?;}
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
    if Format::for_source(source)?.has_media(){return Err(Error::Invalid("complete media migration backup required".into()));}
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
    if format.has_media(){estimate=add_size(estimate,backup_media::estimate(&source.join(backup_media::DB))?)?;}
    policy.check_limit(estimate)?;
    policy.check_space(target, estimate)?;
    db.capture_database(&target.join("library.db"))?;
    // Both SQLite captures happen on the Runtime owner before dispatching
    // the immutable file-copy phase. No control mutation between captures.
    if format.has_media(){backup_media::capture(&source.join(backup_media::DB),&target.join(backup_media::DB))?;}
    super::sync_dir(target)
}

fn finish_at(source: &Path, target: &Path, policy: DiskPolicy,format:Format) -> Result<BackupReport> {
    // The calling owner/runtime excludes CAS/staging mutations throughout.
    // Live checkpoint writes cannot alter the captured standalone database.
    let plan = CopyPlan::collect(source,false,format)?;
    let mut total=add_size(fs::metadata(target.join("library.db"))?.len(),plan.bytes)?;
    if format.has_media(){total=add_size(total,fs::metadata(target.join(backup_media::DB))?.len())?;}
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
    let snapshot=Db::inspect_snapshot(&target.join("library.db"))?;
    if format.has_media(){backup_media::validate(&target.join(backup_media::DB),&entries,&snapshot.books,format==Format::Archive)?;}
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


#[cfg(test)]
mod portable_media_tests{
 use super::*;
 use crate::{Library,local_media::{MediaMetadata,EbookCheckpoint,PdfCheckpoint}};
 #[test]
 fn v2_round_trip_preserves_media_ids_metadata_and_all_local_coordinates(){
  let dir=tempfile::tempdir().unwrap();
  let root=dir.path().join("live");let snapshot=dir.path().join("snapshot");let restored=dir.path().join("restored");
  let mut lib=Library::open(&root).unwrap();let identity=lib.identity().unwrap();
  let mut files=Vec::new();
  for (name,bytes) in [("01.mp3",b"chapter one".as_slice()),("02.mp3",b"chapter two"),("Book.fb2",b"<FictionBook/>"),("Book.pdf",b"%PDF-1.4 fixture")]{
   let path=dir.path().join(name);fs::write(&path,bytes).unwrap();files.push(lib.import_local_media(&path).unwrap());
  }
  let txt=dir.path().join("Notes.txt");fs::write(&txt,b"hello world").unwrap();let txt=lib.import_txt(&txt).unwrap();
  let txt_position=lib.save_checkpoint(&txt.edition_id,5,0).unwrap();
  let audio=lib.save_audio_checkpoint(files[0].id,1234,0).unwrap();
  let metadata=lib.save_local_media_metadata(files[0].id,MediaMetadata{title:"New title".into(),author:"Author".into(),description:"Description".into(),revision:0}).unwrap();
  let ebook=lib.save_ebook_checkpoint(files[2].id,EbookCheckpoint{fingerprint:[42;32],text_len:100,byte_offset:20,revision:0}).unwrap();
  let pdf=lib.save_pdf_checkpoint(files[3].id,PdfCheckpoint{page:3,pages:10,revision:0}).unwrap();
  let group=lib.create_audiobook("Book".into(),vec![files[0].id,files[1].id]).unwrap();
  let group=lib.select_audiobook_chapter(group.id,1,0).unwrap();
  let report=lib.backup(&snapshot).unwrap();
  assert_eq!(report.books,1);assert_eq!(Format::read(&snapshot).unwrap().header(),MEDIA_HEADER);
  assert_eq!(Library::verify_backup(&snapshot).unwrap(),report);
  assert!(Library::open(&snapshot).is_err());
  lib.save_audio_checkpoint(audio.id,2345,audio.revision).unwrap();
  Library::restore_backup(&snapshot,&restored).unwrap();
  let copy=Library::open(&restored).unwrap();
  assert_ne!(copy.identity().unwrap().origin_id,identity.origin_id);
  assert_eq!(copy.resume(&txt.edition_id).unwrap(),txt_position);
  assert_eq!(copy.local_audio_source(audio.id).unwrap().0.position_ms,audio.position_ms);
  assert_eq!(copy.local_media_metadata(audio.id).unwrap(),metadata);
  assert_eq!(copy.ebook_checkpoint(files[2].id,[42;32],100).unwrap(),ebook);
  assert_eq!(copy.pdf_checkpoint(files[3].id,10).unwrap(),pdf);
  assert_eq!(copy.audiobook(group.id).unwrap(),group);
  for item in &files{
   let h=item.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
   assert_eq!(digest(&restored.join("media/objects").join(&h)).unwrap(),(item.bytes,h));
  }
  // Independent snapshot fails verification when a required object disappears.
  let hash=files[1].hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
  fs::remove_file(snapshot.join("media/objects").join(hash)).unwrap();
  assert!(Library::verify_backup(&snapshot).is_err());
 }
 #[test]
 fn v3_round_trip_preserves_deferred_media_and_verified_archive_links(){
  use crate::{archive::{ArchiveMember,ArchiveReadKind},archive_zip::VerifiedZip,media::MediaFormat};
  let dir=tempfile::tempdir().unwrap();
  let root=dir.path().join("live");let snapshot=dir.path().join("snapshot");let restored=dir.path().join("restored");
  let mut lib=Library::open(&root).unwrap();let identity=lib.identity().unwrap();
  let archive=dir.path().join("Book.zip");
  let mut writer=zip::ZipWriter::new(File::create(&archive).unwrap());
  for (name,bytes) in [("disc/01.mp3",b"chapter one".as_slice()),("disc/02.mp3",b"chapter two"),("Book.txt",b"hello world"),("Book.fb2",b"<FictionBook/>")]{
   writer.start_file(name,zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
   writer.write_all(bytes).unwrap();
  }
  writer.finish().unwrap().sync_all().unwrap();
  let prepared=lib.prepare_archive(&archive).unwrap();
  let src=dir.path().join("01.mp3");fs::write(&src,b"chapter one").unwrap();
  let first=lib.import_local_media(&src).unwrap();
  let src2=dir.path().join("02.mp3");fs::write(&src2,b"chapter two").unwrap();
  let (second,deferred)=lib.import_archive_media(&prepared,1,"disc/02.mp3".into(),&src2).unwrap();assert!(deferred);
  let src3=dir.path().join("Book.fb2");fs::write(&src3,b"<FictionBook/>").unwrap();
  let (ebook,deferred)=lib.import_archive_media(&prepared,3,"Book.fb2".into(),&src3).unwrap();assert!(deferred);
  let txt=dir.path().join("Book.txt");fs::write(&txt,b"hello world").unwrap();let txt=lib.import_txt(&txt).unwrap();
  let links=vec![
   ArchiveMember{index:0,name:"disc/01.mp3".into(),edition:first.id,format:first.format,hash:first.hash,bytes:first.bytes},
   ArchiveMember{index:2,name:"Book.txt".into(),edition:uuid::Uuid::parse_str(&txt.edition_id).unwrap(),format:MediaFormat::Txt,hash:Sha256::digest(b"hello world").into(),bytes:11}
  ];
  lib.link_prepared_archive(&prepared,links).unwrap();
  let saved=lib.save_audio_checkpoint(second.id,1234,0).unwrap();
  let bookmark=lib.save_ebook_checkpoint(ebook.id,EbookCheckpoint{fingerprint:[42;32],text_len:100,byte_offset:20,revision:0}).unwrap();
  let group=lib.create_audiobook("Book".into(),vec![first.id,second.id]).unwrap();
  let group=lib.select_audiobook_chapter(group.id,1,0).unwrap();
  let txt_checkpoint=lib.save_checkpoint(&txt.edition_id,5,0).unwrap();
  let object_name=|h:&[u8;32]|h.iter().map(|b|format!("{b:02x}")).collect::<String>();
  let absent=root.join("media/objects").join(object_name(&second.hash));
  assert!(!absent.exists());
  let report=lib.backup(&snapshot).unwrap();
  assert!(Format::read(&snapshot).unwrap()==Format::Archive);
  assert_eq!(Library::verify_backup(&snapshot).unwrap(),report);
  assert!(!absent.exists()); // verification did not materialize live content
  assert!(!snapshot.join("media/objects").join(object_name(&second.hash)).exists());
  assert!(snapshot.join("media/objects").join(object_name(&prepared.object().hash)).is_file());
  fs::remove_file(archive).unwrap();fs::remove_file(src2).unwrap();fs::remove_file(src3).unwrap();
  Library::restore_backup(&snapshot,&restored).unwrap();
  let copy=Library::open(&restored).unwrap();
  assert_ne!(copy.identity().unwrap().origin_id,identity.origin_id);
  assert_eq!(copy.audiobook(group.id).unwrap(),group);
  assert_eq!(copy.resume(&txt.edition_id).unwrap(),txt_checkpoint);
  assert_eq!(copy.ebook_checkpoint(ebook.id,[42;32],100).unwrap(),bookmark);
  assert!(copy.local_audio_source(second.id).is_err());
  for (id,kind,expected) in [(second.id,ArchiveReadKind::Audio,b"chapter two".as_slice()),(ebook.id,ArchiveReadKind::Ebook,b"<FictionBook/>")]{
   let job=copy.archive_recovery(id,kind).unwrap().unwrap();
   let mut z=VerifiedZip::open(File::open(&job.archive_path).unwrap()).unwrap();
   let mut out=tempfile::NamedTempFile::new_in(&job.staging_dir).unwrap();
   assert_eq!(z.copy_member(job.source.member.index as usize,out.as_file_mut()).unwrap(),job.source.member.hash);
   copy.restore_archive_member(job.source,out.path()).unwrap();
   let path=if kind==ArchiveReadKind::Audio{copy.local_audio_source(id).unwrap().1}else{copy.local_ebook_source(id).unwrap().1};
   assert_eq!(fs::read(path).unwrap(),expected);
  }
  assert_eq!(copy.local_audio_source(second.id).unwrap().0,saved);
  // A v2 marker cannot be used to bypass v3's archive validation.
  fs::write(snapshot.join(BACKUP_MARKER),MEDIA_HEADER).unwrap();
  let entries=inventory(&snapshot,Format::Media).unwrap();
  fs::write(snapshot.join(MANIFEST),manifest(&entries,Format::Media)).unwrap();
  assert!(Library::verify_backup(&snapshot).is_err());
  fs::write(snapshot.join(BACKUP_MARKER),ARCHIVE_HEADER).unwrap();
  fs::write(snapshot.join(MANIFEST),manifest(&entries,Format::Archive)).unwrap();
  // Even with a regenerated manifest, a missing retained object is fatal.
  let retained=snapshot.join("media/objects").join(object_name(&prepared.object().hash));
  let raw=fs::read(&retained).unwrap();fs::remove_file(&retained).unwrap();
  let entries=inventory(&snapshot,Format::Archive).unwrap();
  fs::write(snapshot.join(MANIFEST),manifest(&entries,Format::Archive)).unwrap();
  assert!(Library::verify_backup(&snapshot).is_err());
  fs::write(&retained,raw).unwrap();
  // A recomputed manifest cannot hide a forged provenance link.
  let db=snapshot.join(backup_media::DB);
  let c=rusqlite::Connection::open(&db).unwrap();
  c.execute("UPDATE archive_member SET name='wrong/02.mp3' WHERE ordinal=1",[]).unwrap();drop(c);
  let entries=inventory(&snapshot,Format::Archive).unwrap();
  fs::write(snapshot.join(MANIFEST),manifest(&entries,Format::Archive)).unwrap();
  assert!(Library::verify_backup(&snapshot).is_err());
  let invalid=dir.path().join("invalid-restore");
  assert!(Library::restore_backup(&snapshot,&invalid).is_err());
  assert!(!invalid.exists());
 }
 #[test]
 fn v3_refuses_invalid_retained_zip_without_claiming_success(){
  let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
  let mut lib=Library::open(&root).unwrap();
  let source=dir.path().join("01.mp3");fs::write(&source,b"audio").unwrap();
  let item=lib.import_local_media(&source).unwrap();
  let archive=dir.path().join("Book.zip");fs::write(&archive,[42u8;32]).unwrap();
  let link=crate::archive::ArchiveMember{index:0,name:"01.mp3".into(),edition:item.id,format:item.format,hash:item.hash,bytes:item.bytes};
  lib.retain_archive(&archive,vec![link]).unwrap();
  let target=dir.path().join("unsupported-archive");
  assert!(lib.backup(&target).is_err());
  assert!(!target.join(MANIFEST).exists());
  assert!(Library::verify_backup(&target).is_err());
  assert_eq!(lib.local_audio_source(item.id).unwrap().0,item);
 }
 #[test]
 fn v2_refuses_missing_objects_shared_partials_and_unknown_sidecar(){
  let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
  let mut lib=Library::open(&root).unwrap();
  let source=dir.path().join("01.mp3");fs::write(&source,b"audio").unwrap();let item=lib.import_local_media(&source).unwrap();
  let (_,object)=lib.local_audio_source(item.id).unwrap();
  fs::write(root.join("media/partial/unfinished"),b"partial").unwrap();
  assert!(lib.backup(dir.path().join("partial")).is_err());
  fs::remove_file(root.join("media/partial/unfinished")).unwrap();
  fs::remove_file(&object).unwrap();
  let failed=dir.path().join("missing");assert!(lib.backup(&failed).is_err());
  assert!(!failed.join(MANIFEST).exists());assert!(Library::open(&failed).is_err());
  lib.import_local_media(&source).unwrap();
  let c=rusqlite::Connection::open(root.join(backup_media::DB)).unwrap();
  c.pragma_update(None,"user_version",12).unwrap();drop(c);
  let failed=dir.path().join("unsupported");assert!(lib.backup(&failed).is_err());
  assert!(!failed.join(MANIFEST).exists());
 }
}
