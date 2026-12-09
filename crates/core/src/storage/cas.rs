use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

const MAX_TEXT: u64 = 16 * 1024 * 1024;

pub(crate) struct Staged {
    file: NamedTempFile,
    pub hash: String,
    pub bytes: i64,
}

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
        let mut source = File::open(source)?;
        if !source.metadata()?.is_file() {
            return Err(Error::Invalid("source must be a regular file".into()));
        }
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
        super::sync_dir(&self.staging)?;
        Ok(Staged { file, hash: format!("{:x}", hasher.finalize()), bytes: total as i64 })
    }

    pub(crate) fn publish(&self, staged: &Staged) -> Result<()> {
        let dest = self.path(&staged.hash)?;
        // Atomic no-clobber publication on the same filesystem.
        match fs::hard_link(staged.file.path(), &dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        self.read_text(&staged.hash, staged.bytes)?;
        super::sync_dir(&self.objects)?;
        Ok(())
    }

    pub(crate) fn read_text(&self, hash: &str, bytes: i64) -> Result<String> {
        if bytes <= 0 || bytes as u64 > MAX_TEXT {
            return Err(Error::Integrity("invalid stored TXT size".into()));
        }
        let file = File::open(self.path(hash)?)?;
        let mut data = Vec::new();
        file.take(bytes as u64 + 1).read_to_end(&mut data)?;
        if data.len() as i64 != bytes || format!("{:x}", Sha256::digest(&data)) != hash {
            return Err(Error::Integrity(format!("object {hash} does not match manifest")));
        }
        String::from_utf8(data).map_err(|_| Error::Integrity("invalid stored UTF-8".into()))
    }
}
