//! Narrow application-owned contracts for the local reading use case.
//! No connection, transaction handle or filesystem path crosses these ports.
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
