use super::Library;
use crate::{BackupReport, DiskPolicy, Result, storage::backup};
use std::path::Path;
pub(crate) use crate::storage::backup::PreparedBackup;

impl Library {
    /// A standalone, verified snapshot. The destination must not exist.
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<BackupReport> {
        backup::create(&self.db, &self.root, destination.as_ref(), self.disk_policy)
    }

    // Internal split-phase contract: caller holds root lock and exclusive
    // bulk slot until PreparedBackup::finish completes.
    pub(crate) fn prepare_backup(&self, destination: &Path) -> Result<PreparedBackup> {
        backup::prepare(&self.db, &self.root, destination, self.disk_policy)
    }

    /// Check a completed snapshot without opening it as an active library.
    pub fn verify_backup(source: impl AsRef<Path>) -> Result<BackupReport> {
        backup::verify(source.as_ref())
    }

    /// Restore a separate E0 library, not the old device's identity.
    pub fn restore_backup(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<BackupReport> {
        Self::restore_backup_with_disk_policy(source, destination, DiskPolicy::default())
    }

    pub fn restore_backup_with_disk_policy(source: impl AsRef<Path>, destination: impl AsRef<Path>, policy: DiskPolicy) -> Result<BackupReport> {
        backup::restore(source.as_ref(), destination.as_ref(), policy)
    }
}
