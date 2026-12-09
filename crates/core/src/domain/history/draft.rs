//! Durable local position drafts, not published history or traversal evidence.
use super::{Scope,OpId};
use crate::Checkpoint;
use uuid::Uuid;

pub const MAX_HISTORY_DRAFTS:usize=4096;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct DraftWrite {
    pub scope:Scope,
    pub edition:Uuid,
    pub run_start:OpId,
    pub session:Uuid,
    pub byte_offset:i64,
    pub expected_revision:i64,
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProgressDraft {
    pub scope:Scope,
    pub edition:Uuid,
    pub run_start:OpId,
    pub session:Uuid,
    pub checkpoint:Checkpoint,
}
