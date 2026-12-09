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
}
