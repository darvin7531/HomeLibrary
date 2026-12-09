use std::collections::{BTreeMap,BTreeSet};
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
#[cfg(not(feature = "long-lived-journal"))]
pub const MAX_REPLAY_OPERATIONS: usize = 4096;
#[cfg(feature = "long-lived-journal")]
pub const MAX_REPLAY_OPERATIONS: usize = 32768;
pub const MAX_REPLAY_INPUT: usize = 2 * MAX_REPLAY_OPERATIONS;
pub const MAX_DELIVERY_ORIGINS: usize = 32;
pub const MAX_INTEGER: u64 = i64::MAX as u64;
pub const MAX_CHOICE_REFERENCES: usize = 64;
pub const RESUME_POLICY: u16 = 1;
/// Legacy v13 worst-case unique dependency count (per scope). An exact-run
/// choice has at most 128 context IDs + run + 32 delivery + predecessor;
/// selected is already a candidate. Shared choice has no extra run ID.
/// Preserve every v13 graph while bounding expanded history-only replay.
pub const MAX_HISTORY_REQUIRED_EDGES: usize = 4096 * 162;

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

impl TextSpace {
    /// Declared exact TXT coordinates, independent of local edition UUID.
    /// Callers must verify the actual immutable asset before trusting a match.
    pub fn same_coordinates(&self,other:&Self)->bool {
        (1..=MAX_INTEGER).contains(&self.byte_len) && self.byte_len==other.byte_len && self.resource_hash==other.resource_hash
    }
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
    /// Historical explicit choice over exact immutable candidate versions.
    /// The local command must revalidate the context before publication.
    ResumeChosen {
        run_start: OpId,
        policy: u16,
        candidates: BTreeSet<OpId>,
        selected: OpId,
        supersedes_choices: BTreeSet<OpId>,
    },
    /// Historical selection over one observed exact initial-run class.
    /// No position supersession, alias rewrite or proof of local asset bytes.
    SharedResumeChosen {
        policy: u16,
        runs: BTreeSet<OpId>,
        candidates: BTreeSet<OpId>,
        local_choices: BTreeSet<OpId>,
        selected: OpId,
        supersedes_choices: BTreeSet<OpId>,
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
            Self::RunStarted{..}|Self::ResumeChosen{..}|Self::SharedResumeChosen{..} => None,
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

impl Event {
    pub(crate) fn semantic_dependencies(&self) -> impl Iterator<Item=OpId> + '_ {
        let (run, supersedes)=self.position()
            .map_or((None,None),|p|(Some(p.run_start),p.supersedes));
        let choice=match self {
            Event::ResumeChosen{run_start,candidates,selected,supersedes_choices,..} =>
                Some((*run_start,candidates,*selected,supersedes_choices)),
            _=>None,
        };
        let shared=match self {
            Event::SharedResumeChosen{runs,candidates,local_choices,selected,supersedes_choices,..} =>
                Some((runs,candidates,local_choices,*selected,supersedes_choices)),
            _=>None,
        };
        run.into_iter()
            .chain(supersedes)
            .chain(choice.into_iter().flat_map(|(r,c,s,p)|
                std::iter::once(r).chain(std::iter::once(s)).chain(c.iter().copied()).chain(p.iter().copied())))
            .chain(shared.into_iter().flat_map(|(r,c,l,s,p)|
                r.iter().copied().chain(c.iter().copied()).chain(l.iter().copied())
                    .chain(std::iter::once(s)).chain(p.iter().copied())))
    }
}

impl Operation {
    pub(crate) fn required(&self) -> impl Iterator<Item=OpId> + '_ {
        let predecessor=(self.id.seq>1).then(|| OpId{origin:self.id.origin,seq:self.id.seq-1});
        predecessor.into_iter().chain(self.delivery.iter().map(|(origin,seq)|OpId{origin:*origin,seq:*seq}))
            .chain(self.event.semantic_dependencies())
    }
}
