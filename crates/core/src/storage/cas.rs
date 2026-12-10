use crate::{DiskPolicy, Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::os::unix::fs::MetadataExt;
use tempfile::NamedTempFile;
use uuid::Uuid;

const MAX_TEXT: u64 = 16 * 1024 * 1024;

// Linux/Android local-filesystem change detection for a short-lived cache.
// Not a cryptographic proof against external writers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    device: u64,
    inode: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl FileStamp {
    fn from_metadata(m: &fs::Metadata) -> Self {
        Self {
            device: m.dev(), inode: m.ino(), size: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()), ctime: (m.ctime(), m.ctime_nsec()),
        }
    }
}

use crate::application::ports::{ImportBlobStore, StagedText};

#[derive(Clone)]
pub(crate) struct Cas {
    objects: PathBuf,
    staging: PathBuf,
    policy: DiskPolicy,
}

impl Cas {
    pub(crate) fn open(root: &Path, policy: DiskPolicy) -> Result<Self> {
        let objects = root.join("objects");
        let staging = root.join("staging");
        fs::create_dir_all(&objects)?;
        fs::create_dir_all(&staging)?;
        super::sync_dir(root)?;
        Ok(Self { objects, staging, policy })
    }

    fn path(&self, hash: &str) -> Result<PathBuf> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(Error::Integrity("invalid object hash".into()));
        }
        Ok(self.objects.join(hash))
    }

    pub(crate) fn stage(&self, source: &Path) -> Result<StagedText> {
        if !fs::metadata(source)?.is_file() {
            return Err(Error::Invalid("source must be a regular file".into()));
        }
        let mut source = File::open(source)?;
        let initial = source.metadata()?;
        if !initial.is_file() || initial.len() == 0 || initial.len() > MAX_TEXT {
            return Err(Error::Invalid("E0 requires a nonempty regular TXT up to 16 MiB".into()));
        }
        let expected = initial.len();
        self.policy.check_limit(expected)?;
        self.policy.check_space(&self.staging, expected)?;
        let mut file = NamedTempFile::new_in(&self.staging)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let count = source.read(&mut buf)?;
            if count == 0 {
                break;
            }
            total += count as u64;
            if total > expected {
                return Err(Error::Invalid("source grew during import; retry".into()));
            }
            self.policy.check_space(&self.staging, count as u64)?;
            hasher.update(&buf[..count]);
            file.write_all(&buf[..count])?;
        }
        if total != expected || FileStamp::from_metadata(&source.metadata()?) != FileStamp::from_metadata(&initial) {
            return Err(Error::Invalid("source changed during import; retry".into()));
        }
        file.as_file().sync_all()?;
        // Bounded E0 fixture validation; a streaming text parser is deferred.
        let _text = fs::read_to_string(file.path())
            .map_err(|e| if e.kind() == std::io::ErrorKind::InvalidData {
                Error::Invalid("E0 requires UTF-8 TXT".into())
            } else {
                e.into()
            })?;
        let id = Uuid::new_v4().to_string();
        file.persist_noclobber(self.stage_path(&id)?).map_err(|e| e.error)?;
        super::sync_dir(&self.staging)?;
        Ok(StagedText { id, hash: format!("{:x}", hasher.finalize()), bytes: total as i64 })
    }

    fn stage_path(&self, id: &str) -> Result<PathBuf> {
        if Uuid::parse_str(id).ok().map(|u| u.to_string()).as_deref() != Some(id) {
            return Err(Error::Integrity("invalid stage identity".into()));
        }
        Ok(self.staging.join(format!("{id}.part")))
    }

    pub(crate) fn publish(&self, stage_id: &str, hash: &str, bytes: i64) -> Result<()> {
        let dest = self.path(hash)?;
        let stage = self.stage_path(stage_id)?;
        match self.read_text(hash, bytes) {
            Ok(_) => {}
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                Self::verify_text(&stage, hash, bytes)?;
                File::open(&stage)?.sync_all()?;
                match fs::hard_link(&stage, &dest) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
                self.read_text(hash, bytes)?;
            }
            Err(e) => return Err(e),
        }
        File::open(&dest)?.sync_all()?;
        super::sync_dir(&self.objects)?;
        Ok(())
    }

    pub(crate) fn cleanup_stage(&self, id: &str, hash: &str, bytes: i64) -> Result<()> {
        let path = self.stage_path(id)?;
        // Never remove a stage whose bytes no longer match the committed intent.
        match Self::verify_text(&path, hash, bytes) {
            Ok(_) => {}
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        fs::remove_file(path)?;
        super::sync_dir(&self.staging)
    }

    pub(crate) fn stamp(&self, hash: &str, bytes: i64) -> Result<FileStamp> {
        let m = fs::symlink_metadata(self.path(hash)?)?;
        if !m.is_file() || bytes <= 0 || bytes as u64 > MAX_TEXT || m.len() != bytes as u64 {
            return Err(Error::Integrity("invalid object type or size".into()));
        }
        Ok(FileStamp::from_metadata(&m))
    }

    pub(crate) fn read_text(&self, hash: &str, bytes: i64) -> Result<String> {
        Self::verify_text(&self.path(hash)?, hash, bytes)
    }

    /// Publish an already downloaded bounded TXT. No path supplied by peer.
    pub(crate) fn publish_download(&self,hash:&str,bytes:i64,data:&[u8])->Result<()> {
        let destination=self.path(hash)?;
        if bytes<=0 || bytes as u64>MAX_TEXT || data.len() as i64!=bytes ||
            format!("{:x}",Sha256::digest(data))!=hash || std::str::from_utf8(data).is_err(){
            return Err(Error::Integrity("downloaded TXT does not match signed coordinate".into()));
        }
        match self.read_text(hash,bytes){
            Ok(_)=>return Ok(()),
            Err(Error::Io(e)) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e),
        }
        self.policy.check_limit(bytes as u64)?;
        self.policy.check_space(&self.staging,bytes as u64)?;
        let mut stage=NamedTempFile::new_in(&self.staging)?;
        stage.write_all(data)?;
        stage.as_file().sync_all()?;
        match fs::hard_link(stage.path(),&destination){
            Ok(())=>{},
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            Err(e)=>return Err(e.into()),
        }
        self.read_text(hash,bytes)?;
        File::open(destination)?.sync_all()?;
        super::sync_dir(&self.objects)?;
        Ok(())
    }

    fn verify_text(path: &Path, hash: &str, bytes: i64) -> Result<String> {
        if bytes <= 0 || bytes as u64 > MAX_TEXT {
            return Err(Error::Integrity("invalid stored TXT size".into()));
        }
        let path_metadata = fs::symlink_metadata(path)?;
        if !path_metadata.is_file() {
            return Err(Error::Integrity("object is not a regular file".into()));
        }
        let mut file = File::open(path)?;
        let before = FileStamp::from_metadata(&file.metadata()?);
        if before != FileStamp::from_metadata(&path_metadata) {
            return Err(Error::Integrity("object changed before read".into()));
        }
        let mut data = Vec::new();
        (&mut file).take(bytes as u64 + 1).read_to_end(&mut data)?;
        if before != FileStamp::from_metadata(&file.metadata()?)
            || before != FileStamp::from_metadata(&fs::symlink_metadata(path)?) {
            return Err(Error::Integrity("object changed during read".into()));
        }
        if data.len() as i64 != bytes || format!("{:x}", Sha256::digest(&data)) != hash {
            return Err(Error::Integrity(format!("object {hash} does not match manifest")));
        }
        String::from_utf8(data).map_err(|_| Error::Integrity("invalid stored UTF-8".into()))
    }
}

impl crate::application::ports::VerifiedTextSource for Cas {
    type Stamp = FileStamp;
    fn stamp(&self, book: &crate::Book) -> Result<FileStamp> {
        Cas::stamp(self,&book.hash,book.bytes)
    }
    fn read_verified(&self, book: &crate::Book) -> Result<String> {
        self.read_text(&book.hash,book.bytes)
    }
}

impl ImportBlobStore for Cas {
    fn stage_text(&self,source:&Path)->Result<StagedText>{self.stage(source)}
    fn publish_text(&self,stage_id:&str,hash:&str,bytes:i64)->Result<()>{self.publish(stage_id,hash,bytes)}
    fn cleanup_text(&self,stage_id:&str,hash:&str,bytes:i64)->Result<()>{self.cleanup_stage(stage_id,hash,bytes)}
}
