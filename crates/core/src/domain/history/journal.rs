//! Local journal contracts. No trust admission or durable network ACK.
use super::{Scope, MAX_OPERATION_BYTES, MAX_REPLAY_OPERATIONS};

pub const MAX_JOURNAL_SCOPES:usize=64;
/// Total across active and archived scopes, not a production history quota.
pub const MAX_JOURNAL_RECORDS:usize=MAX_REPLAY_OPERATIONS;
pub const MAX_JOURNAL_BATCH:usize=64;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct JournalScope {
    pub scope:Scope,
    pub active:bool,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct JournalReceipt {
    /// Newly committed canonical records, not semantically accepted facts.
    pub inserted:usize,
    pub duplicates:usize,
}

pub(crate) fn check_batch(records:&[Vec<u8>])->crate::Result<()>{
    if records.is_empty()||records.len()>MAX_JOURNAL_BATCH ||
        records.iter().any(|r|r.is_empty()||r.len()>MAX_OPERATION_BYTES){
        return Err(crate::Error::Invalid("history batch must have 1..=64 bounded nonempty records".into()));
    }
    Ok(())
}
