use super::Library;
use crate::{BackupReport, Result, storage::backup};
use std::path::Path;

impl Library {
    /// A standalone, verified snapshot. The destination must not exist.
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<BackupReport> {
        backup::create(&self.db, &self.root, destination.as_ref())
    }

    /// Check a completed snapshot without opening it as an active library.
    pub fn verify_backup(source: impl AsRef<Path>) -> Result<BackupReport> {
        backup::verify(source.as_ref())
    }

    /// Restore a separate E0 library, not the old device's identity.
    pub fn restore_backup(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<BackupReport> {
        backup::restore(source.as_ref(), destination.as_ref())
    }
}
