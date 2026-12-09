use super::model::*;
use crate::history::{MAX_INTEGER, OpId, Scope};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, CatalogError>;

fn valid_id(id: OpId) -> bool {
    !id.origin.is_nil() && (1..=MAX_INTEGER).contains(&id.seq)
}

fn value_size(field: Field, value: &Value, id: OpId) -> Result<usize> {
    match (field, value) {
        (Field::CoverHash, Value::CoverHash(_)) => Ok(32),
        (Field::CoverHash, _) | (_, Value::CoverHash(_)) =>
            Err(CatalogError::Invalid(id, "wrong metadata value type")),
        (_, Value::Text(text)) if !text.is_empty() && text.len() <= MAX_METADATA_TEXT_BYTES =>
            Ok(text.len()),
        (_, Value::Text(_)) => Err(CatalogError::Invalid(id, "metadata text size")),
    }
}

pub(crate) fn validate(scope: Scope, fact: &CatalogFact) -> Result<usize> {
    let id = fact.id;
    let invalid = |why| CatalogError::Invalid(id, why);
    if fact.scope != scope { return Err(CatalogError::ForeignScope(id)); }
    if !valid_id(id) || fact.event.entity().id.is_nil() { return Err(invalid("invalid identity")); }
    let size = match &fact.event {
        CatalogEvent::Create { entity, parent, fields } => {
            if (entity.kind == EntityKind::Edition) != parent.is_some() {
                return Err(invalid("wrong parent requirement"));
            }
            fields.iter().try_fold(0usize, |n, (f, v)| Ok(n + value_size(*f, v, id)?))?
        }
        CatalogEvent::Patch { fields, .. } => {
            if fields.is_empty() { return Err(invalid("empty metadata patch")); }
            let mut size = 0;
            for (field, patch) in fields {
                if patch.observed.len() > MAX_CATALOG_REFS { return Err(CatalogError::Capacity); }
                if let Some(value) = &patch.value { size += value_size(*field, value, id)?; }
            }
            size
        }
        CatalogEvent::Delete { .. } => 0,
        CatalogEvent::NewGeneration { parents, acknowledged_deletes, fields, .. } => {
            if parents.is_empty() { return Err(invalid("generation needs observed predecessors")); }
            if parents.len() > MAX_CATALOG_REFS || acknowledged_deletes.len() > MAX_CATALOG_REFS {
                return Err(CatalogError::Capacity);
            }
            fields.iter().try_fold(0usize, |n, (f, v)| Ok(n + value_size(*f, v, id)?))?
        }
    };
    if fact.event.dependencies().iter().any(|d| !valid_id(*d) ||
        (d.origin == id.origin && d.seq >= id.seq)) {
        return Err(invalid("invalid reference or own future reference"));
    }
    Ok(size)
}

#[derive(Default)]
struct FieldState {
    versions: BTreeMap<OpId, Option<Value>>,
    superseded: BTreeSet<OpId>,
}

impl FieldState {
    fn view(self) -> FieldView {
        let mut alternatives = BTreeMap::<Option<Value>, BTreeSet<OpId>>::new();
        for (id, value) in self.versions {
            if !self.superseded.contains(&id) { alternatives.entry(value).or_default().insert(id); }
        }
        FieldView { alternatives }
    }
}

struct Generation {
    entity: EntityId,
    source: Option<OpId>,
    parents: BTreeSet<OpId>,
    acknowledged: BTreeSet<OpId>,
    fields: BTreeMap<Field, FieldState>,
}

impl Generation {
    fn seeded(entity: EntityId, id: OpId, source: Option<OpId>,
        parents: BTreeSet<OpId>, acknowledged: BTreeSet<OpId>, fields: Fields) -> Self {
        let fields = fields.into_iter().map(|(field, value)| {
            (field, FieldState { versions: BTreeMap::from([(id, Some(value))]), ..Default::default() })
        }).collect();
        Self { entity, source, parents, acknowledged, fields }
    }

    fn view(self) -> GenerationView {
        GenerationView { source: self.source, parents: self.parents,
            acknowledged_deletes: self.acknowledged,
            fields: self.fields.into_iter().map(|(f, s)| (f, s.view())).collect() }
    }
}

struct Entity {
    creation: OpId,
    parent: Option<EntityId>,
    generations: BTreeSet<OpId>,
    superseded: BTreeSet<OpId>,
    deletes: BTreeSet<OpId>,
}

#[derive(Default)]
pub(crate) struct Reducer {
    entities: BTreeMap<EntityId, Entity>,
    creations: BTreeMap<OpId, EntityId>,
    generations: BTreeMap<OpId, Generation>,
    deletes: BTreeMap<OpId, EntityId>,
}

impl Reducer {
    pub(crate) fn apply(&mut self, fact: CatalogFact) -> Result<()> {
        let id = fact.id;
        let invalid = |why| CatalogError::Invalid(id, why);
        let entity = fact.event.entity();
        match fact.event {
            CatalogEvent::Create { parent, fields, .. } => {
                if self.entities.contains_key(&entity) { return Err(invalid("duplicate entity creation")); }
                let parent = match parent {
                    None => None,
                    Some(p) => Some(*self.creations.get(&p)
                        .filter(|key| key.kind == EntityKind::Work)
                        .ok_or_else(|| invalid("parent is not a Work creation"))?),
                };
                self.creations.insert(id, entity);
                self.entities.insert(entity, Entity { creation: id, parent,
                    generations: BTreeSet::from([id]), superseded: BTreeSet::new(), deletes: BTreeSet::new() });
                self.generations.insert(id, Generation::seeded(entity, id, None,
                    BTreeSet::new(), BTreeSet::new(), fields));
            }
            CatalogEvent::Patch { generation, fields, .. } => {
                let target = self.generations.get_mut(&generation).filter(|g| g.entity == entity)
                    .ok_or_else(|| invalid("patch target is not a generation of this entity"))?;
                // Validate every field before touching any. Mixed replay can
                // reject this fact and continue an unrelated origin.
                for (field, patch) in &fields {
                    if patch.observed.iter().any(|v| !target.fields.get(field)
                        .is_some_and(|state| state.versions.contains_key(v))) {
                        return Err(invalid("observed version is not in this field and generation"));
                    }
                }
                for (field, patch) in fields {
                    let state = target.fields.entry(field).or_default();
                    state.superseded.extend(patch.observed);
                    state.versions.insert(id, patch.value);
                }
            }
            CatalogEvent::Delete { generation, .. } => {
                if !self.generations.get(&generation).is_some_and(|g| g.entity == entity) {
                    return Err(invalid("delete target is not a generation of this entity"));
                }
                self.entities.get_mut(&entity).expect("known entity").deletes.insert(id);
                self.deletes.insert(id, entity);
            }
            CatalogEvent::NewGeneration { parents, acknowledged_deletes, source, fields, .. } => {
                let same = |reference| self.generations.get(&reference).is_some_and(|g| g.entity == entity);
                if !same(source) || !parents.iter().copied().all(same) {
                    return Err(invalid("generation source or predecessor belongs to another entity or kind"));
                }
                if acknowledged_deletes.iter().any(|d| self.deletes.get(d) != Some(&entity)) {
                    return Err(invalid("acknowledged fact is not a delete of this entity"));
                }
                let target = self.entities.get_mut(&entity).expect("known entity");
                target.superseded.extend(parents.iter().copied());
                target.generations.insert(id);
                self.generations.insert(id, Generation::seeded(entity, id, Some(source),
                    parents, acknowledged_deletes, fields));
            }
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> CatalogView {
        let mut entities = BTreeMap::new();
        for (key, entity) in self.entities {
            let heads: BTreeSet<_> = entity.generations.difference(&entity.superseded).copied().collect();
            let eligible_heads: BTreeSet<_> = heads.iter().copied().filter(|id|
                entity.deletes.is_subset(&self.generations[id].acknowledged)).collect();
            let own_visibility = match eligible_heads.len() {
                0 => OwnVisibility::DeletedOrUnresolved,
                1 => OwnVisibility::Visible(*eligible_heads.first().expect("one eligible head")),
                _ => OwnVisibility::GenerationConflict,
            };
            let generations = entity.generations.into_iter().map(|id|
                (id, self.generations.remove(&id).expect("known generation").view())).collect();
            entities.insert(key, EntityView { creation: entity.creation, parent: entity.parent,
                generations, heads, eligible_heads, delete_intents: entity.deletes,
                own_visibility, hidden_by_parent: false });
        }
        let visible_works: BTreeSet<_> = entities.iter().filter(|(k, v)|
            k.kind == EntityKind::Work && matches!(v.own_visibility, OwnVisibility::Visible(_)))
            .map(|(k, _)| *k).collect();
        for entity in entities.values_mut() {
            entity.hidden_by_parent = entity.parent.is_some_and(|p| !visible_works.contains(&p));
        }
        CatalogView { entities }
    }
}

/// Deterministic reference reducer. Not an admission API: missing/invalid
/// historical references fail the whole projection rather than silently
/// discarding evidence. The caller must handle authority, admission and
/// pending history before invoking this complete-set projection.
pub fn project_catalog(scope: Scope, input: impl IntoIterator<Item = CatalogFact>) -> Result<CatalogView> {
    if scope.library.is_nil() || scope.epoch.is_nil() { return Err(CatalogError::InvalidScope); }
    let mut facts = BTreeMap::<OpId, CatalogFact>::new();
    let mut value_bytes = 0usize;
    for (index, fact) in input.into_iter().enumerate() {
        if index >= MAX_CATALOG_INPUT { return Err(CatalogError::Capacity); }
        let size = validate(scope, &fact)?;
        if let Some(old) = facts.get(&fact.id) {
            if old != &fact { return Err(CatalogError::Equivocation(fact.id)); }
            continue;
        }
        value_bytes += size;
        if facts.len() >= MAX_CATALOG_FACTS || value_bytes > MAX_CATALOG_VALUE_BYTES {
            return Err(CatalogError::Capacity);
        }
        facts.insert(fact.id, fact);
    }

    let mut pending = BTreeMap::<OpId, usize>::new();
    let mut waiters = BTreeMap::<OpId, Vec<OpId>>::new();
    let mut ready = BTreeSet::new();
    let mut edges = 0usize;
    for (id, fact) in &facts {
        let deps = fact.event.dependencies();
        edges += deps.len();
        if edges > MAX_CATALOG_EDGES { return Err(CatalogError::Capacity); }
        if deps.is_empty() { ready.insert(*id); }
        pending.insert(*id, deps.len());
        for dep in deps {
            if !facts.contains_key(&dep) { return Err(CatalogError::MissingDependency(*id, dep)); }
            waiters.entry(dep).or_default().push(*id);
        }
    }
    let mut reducer = Reducer::default();
    while let Some(id) = ready.pop_first() {
        reducer.apply(facts.remove(&id).expect("ready fact"))?;
        if let Some(dependents) = waiters.remove(&id) {
            for next in dependents {
                let count = pending.get_mut(&next).expect("known dependent");
                *count -= 1;
                if *count == 0 { ready.insert(next); }
            }
        }
    }
    if !facts.is_empty() { return Err(CatalogError::Cycle); }
    Ok(reducer.finish())
}
