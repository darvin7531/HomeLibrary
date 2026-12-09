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
    /// Retained for source compatibility; mixed replay now reports groups.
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
    CompetingCreation(EntityId),
}

/// Read-only collision evidence. Blocked is the union of the roots and
/// their transitive transport/semantic dependents; it is not a claim that
/// removing a root would make every blocked fact valid or accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollisionReport {
    pub(super) creations: BTreeMap<EntityId, BTreeSet<OpId>>,
    pub(super) blocked: BTreeSet<OpId>,
}
impl CollisionReport {
    pub fn creations(&self)->&BTreeMap<EntityId,BTreeSet<OpId>>{&self.creations}
    pub fn blocked(&self)->&BTreeSet<OpId>{&self.blocked}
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
    pub(super) collisions: Option<CollisionReport>,
}

impl MixedReplay {
    pub fn accepted(&self) -> &BTreeMap<OpId, MixedOperation> { &self.accepted }
    pub fn frontier(&self) -> &BTreeMap<Uuid, u64> { &self.frontier }
    pub fn rejected(&self) -> &BTreeMap<OpId, MixedRejection> { &self.rejected }
    pub fn pending(&self) -> &BTreeMap<OpId, BTreeSet<OpId>> { &self.pending }
    pub fn is_complete(&self) -> bool { self.pending.is_empty() && self.rejected.is_empty() && self.collisions.is_none() }
    pub fn collision_report(&self)->Option<&CollisionReport>{self.collisions.as_ref()}
    // Only complete replay retains every unique input fact in accepted.
    // Moving that inventory out avoids keeping another cloned journal
    // while validating an append. An incomplete result loses evidence
    // in this map, so it must never be used for prospective replay.
    pub(crate) fn into_complete_operations(self)->Option<BTreeMap<OpId,MixedOperation>>{
        if self.is_complete(){Some(self.accepted)}else{None}
    }
    /// A possibly incomplete accepted-prefix view for recovery review only.
    /// Missing or stale fields/entities are possible. Never use as current
    /// catalog, local command preconditions, or automatic merge input.
    pub fn diagnostic_catalog(&self)->&CatalogView{&self.catalog}
    pub fn catalog(&self) -> Option<&CatalogView> { self.is_complete().then_some(&self.catalog) }

    /// Verified exact-coordinate initial-run view of the entire accepted
    /// history inventory. This is diagnostic only: no durable aliases,
    /// trust, cross-run supersession or authority to open a local asset.
    /// Never replay filtered history as a separate origin sequence.
    pub fn verified_initial(&self, anchor: OpId, bytes: &[u8])
        -> Result<history::SharedHistory, history::SharedHistoryError> {
        let op = self.accepted.get(&anchor).ok_or(HistoryError::UnknownRun(anchor))?;
        let MixedOperation::History(anchor_fact) = op else {
            return Err(HistoryError::NotRun(anchor).into());
        };
        let accepted = self.accepted.iter().filter_map(|(id, op)| match op {
            MixedOperation::History(op) => Some((*id, op.clone())),
            MixedOperation::Catalog(_) => None,
        }).collect();
        let state = history::Replay { accepted, frontier: BTreeMap::new(),
            rejected: BTreeMap::new(), pending: BTreeMap::new() };
        history::project_verified_initial_from_accepted(
            anchor_fact.scope, &state, anchor, bytes, self.is_complete())
    }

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
