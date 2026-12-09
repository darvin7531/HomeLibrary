//! Narrow application-owned contracts for local reading, import and snapshot capture.
//! No SQL connection or transaction handle crosses these ports.
use crate::{Book, Checkpoint, Result};

pub(crate) trait CheckpointRepository {
    fn lookup(&self, id: &str) -> Result<Book>;
    fn load(&self, id: &str) -> Result<Checkpoint>;
    /// Atomically compare revision, write position and return committed result.
    /// A failed call must not report a newly committed checkpoint.
    fn commit(&mut self, id: &str, offset: i64, expected_revision: i64) -> Result<Checkpoint>;
}

pub(crate) trait VerifiedTextSource {
    type Stamp: Eq;
    /// Change detection token for a trusted immutable local object, not proof
    /// of content integrity. The token must change on ordinary replacement.
    fn stamp(&self, book: &Book) -> Result<Self::Stamp>;
    /// Verify length, content identity and UTF-8 before returning.
    fn read_verified(&self, book: &Book) -> Result<String>;
}


/// Durable staged-data receipt. Paths are not persisted; the storage adapter
/// resolves stage_id within its own root.
pub(crate) struct StagedText {
    pub id: String,
    pub hash: String,
    pub bytes: i64,
}

/// Application-owned intent, including legacy jobs missing recovery metadata.
pub(crate) struct ImportIntent {
    pub id: String,
    pub hash: String,
    pub bytes: i64,
    pub title: Option<String>,
    pub stage_id: Option<String>,
}

pub(crate) trait ImportBlobStore {
    fn stage_text(&self, source: &std::path::Path) -> Result<StagedText>;
    /// Verify and durably publish without replacing an existing object.
    fn publish_text(&self, stage_id: &str, hash: &str, bytes: i64) -> Result<()>;
    /// Only remove a matching stage after catalogue commit.
    fn cleanup_text(&self, stage_id: &str, hash: &str, bytes: i64) -> Result<()>;
}

pub(crate) trait ImportRepository {
    /// Record the intent before publishing; callers retain the stage on error.
    fn record(&self, intent: &ImportIntent) -> Result<()>;
    /// Commit catalogue and job completion atomically.
    fn finish(&mut self, intent: &ImportIntent) -> Result<Book>;
    fn interrupt(&self, id: &str, reason: &str) -> Result<()>;
    fn unfinished(&self, id: &str) -> Result<ImportIntent>;
}

/// Capture on the exclusive live database owner; the destination is a new,
/// standalone file, not a copy of the active WAL database.
pub(crate) trait SnapshotSource {
    fn size_estimate(&self) -> Result<u64>;
    fn capture_database(&self, destination: &std::path::Path) -> Result<()>;
}
