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

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct FreezeDraft {
    pub request:Uuid,
    pub expected:ProgressDraft,
    /// Explicit local active predecessor. Never infer adoption from
    /// knowledge of another device's position.
    pub supersedes:Option<OpId>,
}

impl FreezeDraft {
    pub(crate) fn event(&self)->crate::Result<super::Event>{
        let d=&self.expected;
        if self.request.is_nil()||d.edition.is_nil()||d.session.is_nil()||
            d.checkpoint.revision<=0||d.checkpoint.byte_offset<0 {
            return Err(crate::Error::Invalid("invalid freeze command".into()));
        }
        Ok(super::Event::PositionRecorded{run_start:d.run_start,session:d.session,
            byte_offset:d.checkpoint.byte_offset as u64,kind:super::PositionKind::Active,
            supersedes:self.supersedes})
    }
}
