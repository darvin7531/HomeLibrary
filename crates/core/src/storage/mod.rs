pub(crate) mod backup;
mod backup_media;
pub(crate) mod budget;
pub(crate) mod cas;
pub(crate) mod sqlite;

use crate::{Error, Result};
use std::fs::{File, OpenOptions};
use std::path::Path;

pub(crate) struct RootLock {
    _file: File,
}

impl RootLock {
    pub(crate) fn acquire(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".owner.lock"))?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Self { _file: file }),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Err(Error::Busy),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for RootLock {
    fn drop(&mut self) {
        // flock is associated with the open file description, not this
        // descriptor alone. A concurrent fork or duplicated descriptor
        // can transiently outlive the owner. Explicitly unlock at normal
        // teardown (Library drops SQLite before this field).
        // Drop cannot report I/O errors; closing the file remains fallback.
        let _ = fs2::FileExt::unlock(&self._file);
    }
}

pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod lock_tests {
    use super::*;
    #[test]
    fn owner_drop_releases_lock_even_with_inherited_description() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RootLock::acquire(dir.path()).unwrap();
        // A cloned descriptor shares the open file description, as a
        // transient descriptor inherited across fork would.
        let inherited = owner._file.try_clone().unwrap();
        assert!(matches!(RootLock::acquire(dir.path()), Err(Error::Busy)));
        drop(owner);
        let successor = RootLock::acquire(dir.path()).unwrap();
        drop(inherited);
        assert!(matches!(RootLock::acquire(dir.path()), Err(Error::Busy)));
        drop(successor);
        assert!(RootLock::acquire(dir.path()).is_ok());
    }
}

pub(crate) mod media;

pub(crate) mod local_media;

pub(crate) mod media_bookmark;
