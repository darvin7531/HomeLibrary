use crate::history::{OpId, Scope};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

pub const MAX_CATALOG_FACTS: usize = 4096;
pub const MAX_CATALOG_INPUT: usize = 8192;
pub const MAX_CATALOG_REFS: usize = 64;
pub const MAX_CATALOG_EDGES: usize = 65536;
pub const MAX_METADATA_TEXT_BYTES: usize = 4096;
pub const MAX_CATALOG_VALUE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntityKind { Work, Edition }

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntityId {
    pub kind: EntityKind,
    pub id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field { Title, Author, Series, Volume, Description, CoverHash }

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value { Text(String), CoverHash([u8; 32]) }

pub type Fields = BTreeMap<Field, Value>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPatch {
    /// None is an explicit clear, not absence of a patch.
    pub value: Option<Value>,
    /// Exact versions of this field in this generation only.
    pub observed: BTreeSet<OpId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogEvent {
    Create {
        entity: EntityId,
        /// Immutable creation fact of the parent Work (Edition only).
        parent: Option<OpId>,
        fields: Fields,
    },
    Patch {
        entity: EntityId,
        generation: OpId,
        fields: BTreeMap<Field, FieldPatch>,
    },
    Delete {
        entity: EntityId,
        generation: OpId,
    },
    NewGeneration {
        entity: EntityId,
        /// Explicit observed generation heads, which may now be hidden.
        parents: BTreeSet<OpId>,
        acknowledged_deletes: BTreeSet<OpId>,
        /// Existing same-entity source. Seed values are explicitly supplied,
        /// never copied from an arrival-order current metadata projection.
        source: OpId,
        fields: Fields,
    },
}

impl CatalogEvent {
    pub(crate) fn entity(&self) -> EntityId {
        match self {
            Self::Create { entity, .. } | Self::Patch { entity, .. } |
            Self::Delete { entity, .. } | Self::NewGeneration { entity, .. } => *entity,
        }
    }

    pub(crate) fn dependencies(&self) -> BTreeSet<OpId> {
        match self {
            Self::Create { parent, .. } => parent.iter().copied().collect(),
            Self::Delete { generation, .. } => BTreeSet::from([*generation]),
            Self::Patch { generation, fields, .. } =>
                std::iter::once(*generation).chain(fields.values().flat_map(|p| p.observed.iter().copied())).collect(),
            Self::NewGeneration { parents, acknowledged_deletes, source, .. } =>
                std::iter::once(*source).chain(parents.iter().copied()).chain(acknowledged_deletes.iter().copied()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogFact {
    pub scope: Scope,
    pub id: OpId,
    pub event: CatalogEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FieldView {
    /// Equal concurrent values display once, retaining every version ID.
    /// A clear (None) can itself conflict with a concurrent value.
    pub alternatives: BTreeMap<Option<Value>, BTreeSet<OpId>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationView {
    pub source: Option<OpId>,
    pub parents: BTreeSet<OpId>,
    pub acknowledged_deletes: BTreeSet<OpId>,
    pub fields: BTreeMap<Field, FieldView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnVisibility {
    Visible(OpId),
    DeletedOrUnresolved,
    GenerationConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityView {
    pub creation: OpId,
    pub parent: Option<EntityId>,
    pub generations: BTreeMap<OpId, GenerationView>,
    pub heads: BTreeSet<OpId>,
    pub eligible_heads: BTreeSet<OpId>,
    pub delete_intents: BTreeSet<OpId>,
    pub own_visibility: OwnVisibility,
    /// Separate from own state: restoring a Work cannot restore a deleted Edition.
    pub hidden_by_parent: bool,
}

impl EntityView {
    pub fn visible_generation(&self) -> Option<OpId> {
        match self.own_visibility {
            OwnVisibility::Visible(id) if !self.hidden_by_parent => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CatalogView {
    pub entities: BTreeMap<EntityId, EntityView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("invalid catalog scope")]
    InvalidScope,
    #[error("foreign catalog fact {0:?}")]
    ForeignScope(OpId),
    #[error("invalid catalog fact {0:?}: {1}")]
    Invalid(OpId, &'static str),
    #[error("conflicting immutable catalog fact {0:?}")]
    Equivocation(OpId),
    #[error("missing catalog dependency {1:?} for {0:?}")]
    MissingDependency(OpId, OpId),
    #[error("cyclic catalog dependencies")]
    Cycle,
    #[error("catalog projection capacity exceeded")]
    Capacity,
}
