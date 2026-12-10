//! Local E0 value types. No SQL, UI or network imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub library_id: String,
    pub profile_id: String,
    pub origin_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    pub edition_id: String,
    pub title: String,
    pub hash: String,
    pub bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub byte_offset: i64,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub edition_id: String,
    pub valid: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStatus {
    pub id: String,
    pub title: Option<String>,
    pub state: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub books: usize,
    pub files: usize,
    pub bytes: u64,
    pub unfinished_imports: usize,
    /// Verified immutable reading evidence blocked by catalog collision;
    /// not usable as accepted progress. Restore archives the original scope.
    pub quarantined_drafts:usize,
    pub quarantined_producers:usize,
}

/// Cursor for a single E0 data root, valid until an external DB rewrite.
/// None means end of this pass, not that every job succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryPage {
    pub job_ids: Vec<String>,
    pub next_after: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub attempted: usize,
    pub completed: usize,
    pub interrupted: usize,
    pub next_after: Option<i64>,
}

pub const STARTUP_RECOVERY_LIMIT: usize = 8;

/// Durable request state, distinct from an in-memory runtime ticket.
/// AwaitingSource does not promise that any original bytes are preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurableJobState {
    AwaitingSource,
    Pending,
    Interrupted,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableJob {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub state: DurableJobState,
    pub edition_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableJobPage {
    pub jobs: Vec<DurableJob>,
    pub next_after: Option<String>,
}

/// Local, title-ordered keyset cursor. Pass the previous page's cursor
/// unchanged; concurrent catalog changes do not constitute a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookCursor {
    pub title: String,
    pub edition_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookPage {
    pub books: Vec<Book>,
    pub next_after: Option<BookCursor>,
}

pub const MAX_BOOK_PAGE: usize = 128;

// E1 pure domain; independent of the E0 persistence facade.
pub mod history;

// E1 catalog reference model; no persistence or network admission.
pub mod catalog;

// E1 shared stream reference model, not durable storage.
pub mod mixed_journal;

// E2 unsigned trust-contract and closed-history review; no network admission.
pub mod replication;
