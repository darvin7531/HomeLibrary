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

/// Half-open TXT byte interval [start,end). Validation belongs to replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Interval {
    pub start: u64,
    pub end: u64,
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
    /// A declared observed continuous forward traversal, with its endpoint
    /// as an active position. The evidence producer is not implemented yet.
    /// Schema 1 experimental evidence policy is fixed for this event.
    TraversalRecorded {
        run_start: OpId,
        session: Uuid,
        interval: Interval,
        supersedes: Option<OpId>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Position {
    pub run_start: OpId,
    pub session: Uuid,
    pub offset: u64,
    pub kind: PositionKind,
    pub supersedes: Option<OpId>,
    pub interval: Option<Interval>,
}

impl Event {
    pub(super) fn position(&self) -> Option<Position> {
        match self {
            Self::RunStarted{..} => None,
            Self::PositionRecorded{run_start,session,byte_offset,kind,supersedes} =>
                Some(Position { run_start:*run_start,session:*session,offset:*byte_offset,
                    kind:*kind,supersedes:*supersedes,interval:None }),
            Self::TraversalRecorded{run_start,session,interval,supersedes} =>
                Some(Position { run_start:*run_start,session:*session,offset:interval.end,
                    kind:PositionKind::Active,supersedes:*supersedes,interval:Some(*interval) }),
        }
    }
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
        let (run, supersedes)=self.event.position()
            .map_or((None,None),|p|(Some(p.run_start),p.supersedes));
        predecessor.into_iter()
            .chain(self.delivery.iter().map(|(origin,seq)|OpId{origin:*origin,seq:*seq}))
            .chain(run)
            .chain(supersedes)
    }
}
