use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use uuid::Uuid;

const MAX_TEXT: u64 = 16 * 1024 * 1024;

pub(crate) struct Staged {
    pub id: String,
    pub hash: String,
    pub bytes: i64,
}

#[derive(Clone)]
pub(crate) struct Cas {
    objects: PathBuf,
    staging: PathBuf,
}

impl Cas {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        let objects = root.join("objects");
        let staging = root.join("staging");
        fs::create_dir_all(&objects)?;
        fs::create_dir_all(&staging)?;
        super::sync_dir(root)?;
        Ok(Self { objects, staging })
    }

    fn path(&self, hash: &str) -> Result<PathBuf> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(Error::Integrity("invalid object hash".into()));
        }
        Ok(self.objects.join(hash))
    }

    pub(crate) fn stage(&self, source: &Path) -> Result<Staged> {
        if !fs::metadata(source)?.is_file() {
            return Err(Error::Invalid("source must be a regular file".into()));
        }
        let mut source = File::open(source)?;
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
            if total > MAX_TEXT {
                return Err(Error::Invalid("E0 TXT exceeds 16 MiB".into()));
            }
            hasher.update(&buf[..count]);
            file.write_all(&buf[..count])?;
        }
        if total == 0 {
            return Err(Error::Invalid("empty TXT".into()));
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
        Ok(Staged { id, hash: format!("{:x}", hasher.finalize()), bytes: total as i64 })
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

    pub(crate) fn read_text(&self, hash: &str, bytes: i64) -> Result<String> {
        Self::verify_text(&self.path(hash)?, hash, bytes)
    }

    fn verify_text(path: &Path, hash: &str, bytes: i64) -> Result<String> {
        if bytes <= 0 || bytes as u64 > MAX_TEXT {
            return Err(Error::Integrity("invalid stored TXT size".into()));
        }
        if !fs::metadata(path)?.is_file() {
            return Err(Error::Integrity("object is not a regular file".into()));
        }
        let file = File::open(path)?;
        let mut data = Vec::new();
        file.take(bytes as u64 + 1).read_to_end(&mut data)?;
        if data.len() as i64 != bytes || format!("{:x}", Sha256::digest(&data)) != hash {
            return Err(Error::Integrity(format!("object {hash} does not match manifest")));
        }
        String::from_utf8(data).map_err(|_| Error::Integrity("invalid stored UTF-8".into()))
    }
}
