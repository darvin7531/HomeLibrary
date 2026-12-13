//! Synchronous E0 facade: one owner per data root. No network or UI.
use crate::storage::{RootLock, cas::Cas, sqlite::Db};
use crate::{Book, BookCursor, BookPage, DiskPolicy, MAX_BOOK_PAGE, Error, Identity, RecoveryReport, Result};
use std::path::Path;
pub(crate) mod imports;
pub(crate) mod backup;
mod checkpoint;
pub(crate) mod ports;
mod jobs;
mod history;
mod history_view;
mod activity;
pub use history_view::{LocalHistoryPage,LocalHistoryRun};
mod enrollment;
mod replication;
mod shared_library;
mod transfer;
mod media;
mod shared_progress;
mod media_bookmark;
pub use shared_progress::TxtBookmark;
mod local_media;
mod catalog_search;
pub(crate) mod catalog_reading;
pub(crate) mod reading;

pub struct Library {
    root: std::path::PathBuf,
    db: Db,
    disk_policy: DiskPolicy,
    startup_recovery: RecoveryReport,
    cas: Cas,
    checkpoint_cache: checkpoint::CheckpointCache<crate::storage::cas::FileStamp>,
    active_txt_activity: Option<uuid::Uuid>,
    active_audio_activity: Option<uuid::Uuid>,
    active_document_activity: Option<uuid::Uuid>,
    // Drop the database before releasing the process lock.
    _lock: RootLock,
}

impl Library {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_disk_policy(root, DiskPolicy::default())
    }

    pub fn open_with_disk_policy(root: impl AsRef<Path>, disk_policy: DiskPolicy) -> Result<Self> {
        let root = root.as_ref();
        // Check before acquiring the lock: even a rejected open must not
        // create .owner.lock inside an immutable snapshot.
        reject_snapshot_root(root)?;
        let lock = RootLock::acquire(root)?;
        let canonical_root = root.canonicalize()?;
        let root = canonical_root.as_path();
        reject_snapshot_root(root)?;
        let initialized = root.join(".initialized").try_exists()?;
        let db_path = root.join("library.db");
        if !db_path.try_exists()? {
            let mut retained_data = initialized
                || root.join("library.db-wal").try_exists()?
                || root.join("library.db-shm").try_exists()?
                || root.join("local-media.db").try_exists()?
                || root.join("media-bookmarks.db").try_exists()?
                || root.join("enrollment.db").try_exists()?
                || root.join(".enrollment-initialized").try_exists()?;
            for directory in ["objects", "staging", "media"] {
                let path = root.join(directory);
                if path.try_exists()? && std::fs::read_dir(path)?.next().is_some() {
                    retained_data = true;
                }
            }
            if retained_data {
                return Err(Error::Integrity("database missing in an existing data root; restore required".into()));
            }
        }
        let cas = Cas::open(root, disk_policy)?;
        let db = Db::open(&db_path, initialized, disk_policy)?;
        if !initialized {
            let marker = std::fs::OpenOptions::new()
                .write(true).create_new(true).open(root.join(".initialized"))?;
            marker.sync_all()?;
            crate::storage::sync_dir(root)?;
        }
        let mut library = Self { root: canonical_root, db, disk_policy, startup_recovery: RecoveryReport::default(), cas, checkpoint_cache: checkpoint::CheckpointCache::default(), active_txt_activity:None, active_audio_activity:None, active_document_activity:None, _lock: lock };
        library.recover_imports()?;
        Ok(library)
    }

    pub fn identity(&self) -> Result<Identity> {
        self.db.identity()
    }

    pub fn list(&self) -> Result<Vec<Book>> {
        self.db.list()
    }

    /// Same binary title/edition ordering as list(), bounded result size.
    /// This is live traversal, not a transaction spanning multiple requests.
    pub fn list_page(&self, after: Option<&BookCursor>, limit: usize) -> Result<BookPage> {
        if !(1..=MAX_BOOK_PAGE).contains(&limit) {
            return Err(Error::Invalid("catalog page limit must be 1..=128".into()));
        }
        self.db.list_page(after, limit)
    }


}

fn reject_snapshot_root(root: &Path) -> Result<()> {
    for name in [".restore-incomplete", ".backup", "manifest.tsv"] {
        if root.join(name).try_exists()? {
            return Err(Error::Integrity("incomplete restore or backup directory; use restore into a new root".into()));
        }
    }
    Ok(())
}

mod shared_metadata;
pub use shared_metadata::SharedMetadata;

pub use media::{ProgressIntent,AutoProgressResult};
