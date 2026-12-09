use std::collections::BTreeMap;
use uuid::Uuid;

/// Experimental single-epoch scope. No authority or epoch transition here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub library: Uuid,
    pub epoch: Uuid,
}

/// Unique only within Scope. Sequence zero is not an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OpId {
    pub origin: Uuid,
    pub seq: u64,
}

pub const OP_SCHEMA: u16 = 1;
pub const MAX_REPLAY_INPUT: usize = 8192;
pub const MAX_REPLAY_OPERATIONS: usize = 4096;
pub const MAX_DELIVERY_ORIGINS: usize = 32;
pub const MAX_INTEGER: u64 = i64::MAX as u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind { Initial, Reread }

/// TXT reference coordinates only. These describe declared immutable space,
/// not verified local assets or an equivalence mapping between editions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpace {
    pub edition: Uuid,
    pub resource_hash: [u8; 32],
    pub byte_len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionKind {
    Opened,
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    RunStarted {
        profile: Uuid,
        run: Uuid,
        kind: RunKind,
        space: TextSpace,
    },
    PositionRecorded {
        /// Exact historical creation fact, not current projection.
        run_start: OpId,
        session: Uuid,
        byte_offset: u64,
        kind: PositionKind,
        /// Explicit same-session, same-kind intent lineage, NOT inferred
        /// from the delivery frontier. Coverage is a later slice.
        supersedes: Option<OpId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub scope: Scope,
    pub id: OpId,
    pub schema: u16,
    /// Transport dependencies only; own predecessor is implicit.
    pub delivery: BTreeMap<Uuid, u64>,
    pub event: Event,
}

impl Operation {
    pub(super) fn required(&self) -> impl Iterator<Item=OpId> + '_ {
        let predecessor=(self.id.seq>1).then(|| OpId{origin:self.id.origin,seq:self.id.seq-1});
        let (run, supersedes)=match &self.event {
            Event::RunStarted{..}=>(None,None),
            Event::PositionRecorded{run_start,supersedes,..}=>(Some(*run_start),*supersedes),
        };
        predecessor.into_iter()
            .chain(self.delivery.iter().map(|(origin,seq)|OpId{origin:*origin,seq:*seq}))
            .chain(run)
            .chain(supersedes)
    }
}
