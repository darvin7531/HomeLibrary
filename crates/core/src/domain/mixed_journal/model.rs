use crate::{catalog::{CatalogError, CatalogFact, CatalogView, EntityId}, history::{
    self, HistoryError, HistoryView, OpId, Operation, Recommendation, Rejection, ReplayError, Scope}};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

pub const CATALOG_ENVELOPE_SCHEMA: u16 = 1;
pub const MAX_MIXED_INPUT: usize = history::MAX_REPLAY_INPUT;
pub const MAX_MIXED_OPERATIONS: usize = history::MAX_REPLAY_OPERATIONS;
pub const MAX_MIXED_EDGES: usize = 262_144;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEnvelope {
    pub schema: u16,
    pub fact: CatalogFact,
    /// Transport dependencies, not implicit metadata supersession.
    pub delivery: BTreeMap<Uuid, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixedOperation {
    History(Operation),
    Catalog(CatalogEnvelope),
}

impl MixedOperation {
    pub fn id(&self) -> OpId {
        match self { Self::History(op) => op.id, Self::Catalog(op) => op.fact.id }
    }
    pub fn scope(&self) -> Scope {
        match self { Self::History(op) => op.scope, Self::Catalog(op) => op.fact.scope }
    }
    pub(super) fn required(&self) -> BTreeSet<OpId> {
        match self {
            Self::History(op) => op.required().collect(),
            Self::Catalog(op) => {
                let id = op.fact.id;
                let predecessor = (id.seq > 1).then(|| OpId { origin: id.origin, seq: id.seq - 1 });
                predecessor.into_iter().chain(op.delivery.iter().map(|(origin, seq)| OpId { origin: *origin, seq: *seq }))
                    .chain(op.fact.event.dependencies()).collect()
            }
        }
    }
}

impl From<Operation> for MixedOperation {
    fn from(value: Operation) -> Self { Self::History(value) }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MixedError {
    #[error("invalid mixed replay scope")]
    InvalidScope,
    #[error(transparent)]
    History(#[from] ReplayError),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("unknown catalog envelope schema {1} at {0:?}")]
    UnsupportedCatalog(OpId, u16),
    #[error("invalid catalog envelope {0:?}: {1}")]
    InvalidCatalog(OpId, &'static str),
    #[error("conflicting immutable operation {0:?}")]
    Equivocation(OpId),
    #[error("competing entity creation for {0:?}: {1:?} and {2:?}")]
    CompetingCreation(EntityId, OpId, OpId),
    #[error("mixed replay capacity exceeded")]
    Capacity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixedRejection {
    History(Rejection),
    Catalog(CatalogError),
    CrossDomainReference,
}

/// The accepted prefix is semantic, in-memory evidence only. A partial
/// catalog projection is deliberately not exposed as a current catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixedReplay {
    pub(super) accepted: BTreeMap<OpId, MixedOperation>,
    pub(super) frontier: BTreeMap<Uuid, u64>,
    pub(super) rejected: BTreeMap<OpId, MixedRejection>,
    pub(super) pending: BTreeMap<OpId, BTreeSet<OpId>>,
    pub(super) catalog: CatalogView,
}

impl MixedReplay {
    pub fn accepted(&self) -> &BTreeMap<OpId, MixedOperation> { &self.accepted }
    pub fn frontier(&self) -> &BTreeMap<Uuid, u64> { &self.frontier }
    pub fn rejected(&self) -> &BTreeMap<OpId, MixedRejection> { &self.rejected }
    pub fn pending(&self) -> &BTreeMap<OpId, BTreeSet<OpId>> { &self.pending }
    pub fn is_complete(&self) -> bool { self.pending.is_empty() && self.rejected.is_empty() }
    pub fn catalog(&self) -> Option<&CatalogView> { self.is_complete().then_some(&self.catalog) }

    /// The history projection consumes only accepted history facts, without
    /// replaying their filtered sequence. Global incompleteness disables auto
    /// recommendation, even when the missing/rejected fact belongs to catalog.
    pub fn history(&self, run_start: OpId) -> Result<HistoryView, HistoryError> {
        let accepted = self.accepted.iter().filter_map(|(id, op)| match op {
            MixedOperation::History(op) => Some((*id, op.clone())),
            MixedOperation::Catalog(_) => None,
        }).collect();
        // Internal projection adapter only: not a history-only admission
        // result, not exposed to the caller, no invented gap fillers.
        let state = history::Replay { accepted, frontier: BTreeMap::new(),
            rejected: BTreeMap::new(), pending: BTreeMap::new() };
        let mut view = history::project_history_from_replay(&state, run_start)?;
        if !self.is_complete() { view.recommendation = Recommendation::Incomplete; }
        Ok(view)
    }
}
