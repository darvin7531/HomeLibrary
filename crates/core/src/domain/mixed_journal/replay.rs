use super::{model::*,budget::ReplayBudget};
use crate::{catalog::{CatalogReducer, CatalogError, CatalogEvent, validate_catalog_fact},
    history::{self, MAX_DELIVERY_ORIGINS, MAX_INTEGER, OpId, Operation, Scope}};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, MixedError>;

pub(super) fn validate(scope: Scope, op: &MixedOperation) -> Result<usize> {
    if scope.library.is_nil() || scope.epoch.is_nil() { return Err(MixedError::InvalidScope); }
    match op {
        MixedOperation::History(op) => {
            history::validate_history_operation(scope, op)?;
            Ok(0)
        }
        MixedOperation::Catalog(op) => {
            let id = op.fact.id;
            if op.schema != CATALOG_ENVELOPE_SCHEMA {
                return Err(MixedError::UnsupportedCatalog(id, op.schema));
            }
            if op.delivery.len() > MAX_DELIVERY_ORIGINS {
                return Err(MixedError::InvalidCatalog(id, "too many delivery origins"));
            }
            if op.delivery.iter().any(|(origin, seq)| origin.is_nil() || !(1..=MAX_INTEGER).contains(seq) ||
                (*origin == id.origin && *seq >= id.seq)) {
                return Err(MixedError::InvalidCatalog(id, "invalid delivery dependency"));
            }
            Ok(validate_catalog_fact(scope, &op.fact)?)
        }
    }
}

/// A deterministic finite reference replay with one contiguous origin stream.
/// History and catalog semantic validation are separate from transport
/// predecessor/delivery dependencies. Invalid semantic operations do not
/// release their waiters. All competing entity creations are quarantined
/// (even when one is pending); their dependents cannot advance. Independent
/// prefixes may still replay, but the current catalog is withheld. Never
/// choose an arrival-order winner. No trust/authorization or persistence.
pub fn replay_mixed(scope: Scope, input: impl IntoIterator<Item = MixedOperation>) -> Result<MixedReplay> {
    if scope.library.is_nil() || scope.epoch.is_nil() { return Err(MixedError::InvalidScope); }
    let mut remaining = BTreeMap::<OpId, MixedOperation>::new();
    let mut budget = ReplayBudget::default();
    for (index, op) in input.into_iter().enumerate() {
        if index >= MAX_MIXED_INPUT { return Err(MixedError::Capacity); }
        let size = validate(scope, &op)?;
        let id = op.id();
        if let Some(old) = remaining.get(&id) {
            if old != &op { return Err(MixedError::Equivocation(id)); }
            continue;
        }
        budget.add_validated(&op,size)?;
        remaining.insert(id, op);
    }

    // Legacy-only replay has its own bounded reference contract. Do not
    // retroactively impose mixed graph limits on previously valid history.
    if !budget.has_catalog() {
        let old=history::replay(scope,remaining.into_values().map(|op|match op {
            MixedOperation::History(h)=>h,
            MixedOperation::Catalog(_)=>unreachable!("no catalog facts"),
        }))?;
        return Ok(MixedReplay{
            accepted:old.accepted.into_iter().map(|(id,op)|(id,op.into())).collect(),
            frontier:old.frontier,
            rejected:old.rejected.into_iter().map(|(id,reason)|(id,MixedRejection::History(reason))).collect(),
            pending:old.pending,catalog:Default::default(),collisions:None,
        });
    }

    let mut creations = BTreeMap::<_,BTreeSet<OpId>>::new();
    let mut pending = BTreeMap::<OpId, BTreeSet<OpId>>::new();
    let mut waiters = BTreeMap::<OpId, BTreeSet<OpId>>::new();
    let mut ready = BTreeSet::new();
    for (id, op) in &remaining {
        if let MixedOperation::Catalog(c) = op
            && let CatalogEvent::Create { entity, .. } = &c.fact.event {
            creations.entry(*entity).or_default().insert(*id);
        }
        let deps = op.required();
        if deps.is_empty() { ready.insert(*id); }
        for dep in &deps { waiters.entry(*dep).or_default().insert(*id); }
        pending.insert(*id, deps);
    }

    creations.retain(|_,ids|ids.len()>1);
    let roots=creations.iter().flat_map(|(entity,ids)|ids.iter().map(move |id|(*id,*entity)))
        .collect::<BTreeMap<_,_>>();
    // Walk the existing bounded reverse graph once. Missing predecessors do
    // not hide a collision root; no per-root traversal or fabricated gaps.
    let mut blocked=roots.keys().copied().collect::<BTreeSet<_>>();
    let mut queue=blocked.iter().copied().collect::<std::collections::VecDeque<_>>();
    while let Some(id)=queue.pop_front(){
        if let Some(dependents)=waiters.get(&id){
            for dependent in dependents{
                if blocked.insert(*dependent){queue.push_back(*dependent);}
            }
        }
    }
    let collisions=(!creations.is_empty()).then_some(CollisionReport{creations,blocked});

    let mut accepted = BTreeMap::<OpId, MixedOperation>::new();
    let mut history_facts = BTreeMap::<OpId, Operation>::new();
    let mut reducer = CatalogReducer::default();
    let mut rejected = BTreeMap::new();
    let mut frontier = BTreeMap::new();
    while let Some(id) = ready.pop_first() {
        let op = remaining.remove(&id).expect("ready operation");
        pending.remove(&id);
        if let Some(entity)=roots.get(&id){
            rejected.insert(id,MixedRejection::CompetingCreation(*entity));
            continue;
        }
        let result = match &op {
            MixedOperation::History(h) => {
                if h.event.semantic_dependencies().any(|d| !history_facts.contains_key(&d)) {
                    Err(MixedRejection::CrossDomainReference)
                } else {
                    history::history_semantics(h, &history_facts).map_err(MixedRejection::History)
                }
            }
            MixedOperation::Catalog(c) => {
                if c.fact.event.dependencies().iter().any(|d| !matches!(accepted.get(d), Some(MixedOperation::Catalog(_)))) {
                    Err(MixedRejection::CrossDomainReference)
                } else {
                    match reducer.apply(c.fact.clone()) {
                        Ok(()) => Ok(()),
                        Err(e @ CatalogError::Invalid(..)) => Err(MixedRejection::Catalog(e)),
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        };
        if let Err(reason) = result {
            rejected.insert(id, reason);
            continue;
        }
        if let MixedOperation::History(h) = &op { history_facts.insert(id, h.clone()); }
        accepted.insert(id, op);
        frontier.insert(id.origin, id.seq);
        if let Some(dependents) = waiters.remove(&id) {
            for next in dependents {
                let deps = pending.get_mut(&next).expect("waiting dependent");
                deps.remove(&id);
                if deps.is_empty() { ready.insert(next); }
            }
        }
    }
    Ok(MixedReplay { accepted, frontier, rejected, pending, catalog: reducer.finish(), collisions })
}
