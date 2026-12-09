//! Local producer fencing. Generation is not authentication or a wire fact.
use super::{Scope,OpId};
use uuid::Uuid;

pub const MAX_HISTORY_PRODUCERS:usize=4096;

/// Explicit coordinator command. Zero means no prior producer exists.
/// A claim rotates the generation even when run and session stay unchanged.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProducerClaim {
    pub scope:Scope,
    pub edition:Uuid,
    pub run_start:OpId,
    pub session:Uuid,
    pub expected_generation:i64,
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProducerLease {
    pub scope:Scope,
    pub edition:Uuid,
    pub run_start:OpId,
    pub session:Uuid,
    pub generation:i64,
}
