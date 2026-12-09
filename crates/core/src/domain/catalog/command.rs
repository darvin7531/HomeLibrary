//! Optimistic local intent checks against a complete current fact set.
//! These are not remote admission rules: historical remote edits may be
//! valid even when they would be stale as a new local command.
use super::{model::*, project_catalog};
use crate::history::{OpId, Scope};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub type FieldVersions = BTreeMap<Field, BTreeSet<OpId>>;
pub type GenerationVersions = BTreeMap<OpId, FieldVersions>;

impl FieldView {
    /// Include every version, even when equal values display as one.
    pub fn version_ids(&self) -> BTreeSet<OpId> {
        self.alternatives.values().flatten().copied().collect()
    }
}

impl GenerationView {
    pub fn field_versions(&self) -> FieldVersions {
        self.fields.iter().map(|(field, view)| (*field, view.version_ids())).collect()
    }
}

/// For creation of an Edition, require the exact visible parent generation.
/// The emitted fact still references the immutable Work creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParentContext {
    pub work: EntityId,
    pub generation: OpId,
}

/// An editing screen's observed identity. A restored parent has a new
/// generation even when its child's generation is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditTarget {
    pub entity: EntityId,
    pub generation: OpId,
    pub parent_generation: Option<OpId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationContext {
    pub heads: BTreeSet<OpId>,
    pub deletes: BTreeSet<OpId>,
}

impl EntityView {
    pub fn generation_context(&self) -> GenerationContext {
        GenerationContext { heads: self.heads.clone(), deletes: self.delete_intents.clone() }
    }

    /// The caller previews every head and the selected source. Include
    /// suppressed heads: resolving one must not silently discard unseen edits.
    pub fn restoration_versions(&self, source: OpId) -> Option<GenerationVersions> {
        self.heads.iter().copied().chain([source]).map(|id|
            self.generations.get(&id).map(|g| (id, g.field_versions()))).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalCatalogCommand {
    Create {
        entity: EntityId,
        parent: Option<ParentContext>,
        fields: Fields,
    },
    Patch {
        target: EditTarget,
        /// Every modified field must name its exact observed head versions.
        /// Disjoint fields can be edited independently.
        fields: BTreeMap<Field, FieldPatch>,
    },
    Delete {
        target: EditTarget,
        expected: GenerationContext,
    },
    RestoreOrResolve {
        entity: EntityId,
        parent_generation: Option<OpId>,
        expected: GenerationContext,
        source: OpId,
        reviewed_versions: GenerationVersions,
        /// Explicit complete seed: omissions are not copied from old fields.
        fields: Fields,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogCommandError {
    #[error(transparent)]
    Projection(#[from] CatalogError),
    #[error("stale catalog intent: {0}")]
    Stale(&'static str),
    #[error("invalid catalog command: {0}")]
    Invalid(&'static str),
    #[error("catalog operation identity is already used or behind known local facts")]
    StaleOperationId,
}

type Result<T> = std::result::Result<T, CatalogCommandError>;

fn entity(view: &CatalogView, key: EntityId) -> Result<&EntityView> {
    view.entities.get(&key).ok_or(CatalogCommandError::Stale("entity missing"))
}

fn check_parent(view: &CatalogView, e: &EntityView, expected: Option<OpId>) -> Result<()> {
    match e.parent {
        None if expected.is_none() => Ok(()),
        Some(parent) if expected.is_some() && entity(view, parent)?.visible_generation() == expected => Ok(()),
        _ => Err(CatalogCommandError::Stale("parent visibility or generation changed")),
    }
}

fn edit_target(view: &CatalogView, target: EditTarget) -> Result<&EntityView> {
    let e = entity(view, target.entity)?;
    check_parent(view, e, target.parent_generation)?;
    if e.visible_generation() != Some(target.generation) {
        return Err(CatalogCommandError::Stale("target generation changed or hidden"));
    }
    Ok(e)
}

fn check_generation(e: &EntityView, expected: &GenerationContext) -> Result<()> {
    if e.heads != expected.heads || e.delete_intents != expected.deletes {
        return Err(CatalogCommandError::Stale("generation heads or delete intents changed"));
    }
    Ok(())
}

// Only callers with a verified complete current view may use this helper.
// Shape/budget/admission checks still require prospective replay.
pub(crate) fn prepare_event_from_complete_view(view: &CatalogView, command: &LocalCatalogCommand) -> Result<CatalogEvent> {
    match command {
        LocalCatalogCommand::Create { entity: key, parent, fields } => {
            if view.entities.contains_key(key) {
                return Err(CatalogCommandError::Stale("entity already exists; use explicit restore"));
            }
            let parent = match (key.kind, parent) {
                (EntityKind::Work, None) => None,
                (EntityKind::Edition, Some(p)) if p.work.kind == EntityKind::Work => {
                    let e = entity(view, p.work)?;
                    if e.visible_generation() != Some(p.generation) {
                        return Err(CatalogCommandError::Stale("creation parent changed or hidden"));
                    }
                    Some(e.creation)
                }
                _ => return Err(CatalogCommandError::Invalid("wrong parent requirement")),
            };
            Ok(CatalogEvent::Create { entity: *key, parent, fields: fields.clone() })
        }
        LocalCatalogCommand::Patch { target, fields } => {
            let e = edit_target(view, *target)?;
            let generation = &e.generations[&target.generation];
            for (field, patch) in fields {
                let current = generation.fields.get(field).map(FieldView::version_ids).unwrap_or_default();
                if patch.observed != current {
                    return Err(CatalogCommandError::Stale("edited field versions changed"));
                }
            }
            Ok(CatalogEvent::Patch { entity: target.entity, generation: target.generation, fields: fields.clone() })
        }
        LocalCatalogCommand::Delete { target, expected } => {
            let e = edit_target(view, *target)?;
            check_generation(e, expected)?;
            // Delete is an explicit entity-wide intent, not a metadata edit.
            // Independent changes to fields do not invalidate this intent.
            Ok(CatalogEvent::Delete { entity: target.entity, generation: target.generation })
        }
        LocalCatalogCommand::RestoreOrResolve { entity: key, parent_generation, expected, source,
            reviewed_versions, fields } => {
            let e = entity(view, *key)?;
            check_parent(view, e, *parent_generation)?;
            check_generation(e, expected)?;
            if matches!(e.own_visibility, OwnVisibility::Visible(_)) && e.heads.len() == 1 {
                return Err(CatalogCommandError::Invalid("healthy visible entity needs no new generation"));
            }
            let current = e.restoration_versions(*source)
                .ok_or(CatalogCommandError::Invalid("source is not a generation of this entity"))?;
            if current != *reviewed_versions {
                return Err(CatalogCommandError::Stale("reviewed generation metadata changed"));
            }
            Ok(CatalogEvent::NewGeneration { entity: *key, parents: expected.heads.clone(),
                acknowledged_deletes: expected.deletes.clone(), source: *source, fields: fields.clone() })
        }
    }
}

/// Prepare a typed fact against the current complete effective catalog.
/// The supplied ID is tentative, not allocated here. Require a later local
/// writer to validate and append in the same transaction, with a durable
/// request receipt. This function neither admits remote facts nor reserves
/// sequences. Gaps are allowed because other domain facts may use those IDs.
/// Prospective full replay verifies bounds, value types and references.
pub fn prepare_catalog_command(scope: Scope, facts: &[CatalogFact], id: OpId,
    command: &LocalCatalogCommand) -> Result<CatalogFact> {
    let view = project_catalog(scope, facts.iter().cloned())?;
    if facts.iter().any(|f| f.id.origin == id.origin && f.id.seq >= id.seq) {
        return Err(CatalogCommandError::StaleOperationId);
    }
    let event = prepare_event_from_complete_view(&view, command)?;
    drop(view);
    let fact = CatalogFact { scope, id, event };
    project_catalog(scope, facts.iter().cloned().chain([fact.clone()]))?;
    Ok(fact)
}
