use super::Library;
use crate::{BackupReport, DiskPolicy, Result, storage::backup};
use std::path::Path;
pub(crate) use crate::storage::backup::PreparedBackup;

impl Library {
    // Portable snapshots intentionally do not transplant device trust or
    // incomplete shared assets. Keep the existing v1 semantics for TXT-only
    // roots; v2 is a local-media snapshot, not an enrolled-device recovery.
    fn guard_media_backup(&self)->Result<()> {
        let local=self.root.join("local-media.db").try_exists()?;
        if self.root.join("media-bookmarks.db").try_exists()?{
            return Err(crate::Error::Invalid("shared media bookmark backup not implemented; preserve complete root".into()));
        }
        let enrolled=self.root.join("enrollment.db").try_exists()?||self.root.join(".enrollment-initialized").try_exists()?;
        let txt_only=local&&enrolled&&backup::txt_series_only(&self.root)?;
        if local&&enrolled&&!txt_only{
            return Err(crate::Error::Invalid("portable media backup of enrolled roots not implemented; preserve complete root".into()));
        }
        let media=self.root.join("media");
        if media.try_exists()?{
            if !std::fs::symlink_metadata(&media)?.is_dir(){return Err(crate::Error::Integrity("invalid media directory".into()));}
            for entry in std::fs::read_dir(&media)?{
                let entry=entry?;
                let name=entry.file_name();
                if !["objects","manifests","partial"].iter().any(|n|name==std::ffi::OsStr::new(n))
                    ||!entry.file_type()?.is_dir(){
                    return Err(crate::Error::Integrity("unexpected media directory entry".into()));
                }
                if (!local||txt_only||name!="objects")&&std::fs::read_dir(entry.path())?.next().is_some(){
                    return Err(crate::Error::Invalid("unsupported shared or partial media backup; preserve complete root".into()));
                }
            }
        }
        Ok(())
    }

    /// A standalone, verified snapshot. The destination must not exist.
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<BackupReport> {
        self.guard_media_backup()?;
        backup::create(&self.db, &self.root, destination.as_ref(), self.disk_policy)
    }

    // Internal split-phase contract: caller holds root lock and exclusive
    // bulk slot until PreparedBackup::finish completes.
    pub(crate) fn prepare_backup(&self, destination: &Path) -> Result<PreparedBackup> {
        self.guard_media_backup()?;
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
