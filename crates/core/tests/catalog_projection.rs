use homelibrary_core::{catalog::*, history::{OpId, Scope}};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn scope() -> Scope { Scope { library: u(1), epoch: u(2) } }
fn id(n: u128) -> OpId { OpId { origin: u(n), seq: 1 } }
fn work(n: u128) -> EntityId { EntityId { kind: EntityKind::Work, id: u(n) } }
fn edition(n: u128) -> EntityId { EntityId { kind: EntityKind::Edition, id: u(n) } }
fn refs(ids: &[OpId]) -> BTreeSet<OpId> { ids.iter().copied().collect() }
fn text(s: &str) -> Value { Value::Text(s.into()) }
fn seed(s: &str) -> Fields { BTreeMap::from([(Field::Title, text(s))]) }
fn fact(n: u128, event: CatalogEvent) -> CatalogFact { CatalogFact { scope: scope(), id: id(n), event } }
fn create(n: u128, entity: EntityId, parent: Option<OpId>) -> CatalogFact {
    fact(n, CatalogEvent::Create { entity, parent, fields: seed("original") })
}
fn patch(n: u128, entity: EntityId, generation: OpId, field: Field, value: Option<Value>, seen: &[OpId]) -> CatalogFact {
    fact(n, CatalogEvent::Patch { entity, generation, fields: BTreeMap::from([(field, FieldPatch { value, observed: refs(seen) })]) })
}
fn delete(n: u128, entity: EntityId, generation: OpId) -> CatalogFact {
    fact(n, CatalogEvent::Delete { entity, generation })
}
fn restore(n: u128, entity: EntityId, source: OpId, heads: &[OpId], deletes: &[OpId], title: &str) -> CatalogFact {
    fact(n, CatalogEvent::NewGeneration { entity, source, parents: refs(heads),
        acknowledged_deletes: refs(deletes), fields: seed(title) })
}
fn view(facts: &[CatalogFact]) -> CatalogView { project_catalog(scope(), facts.iter().cloned()).unwrap() }
fn field(v: &CatalogView, e: EntityId, g: OpId, f: Field) -> &FieldView {
    &v.entities[&e].generations[&g].fields[&f]
}
fn assert_permutations(facts: &mut [CatalogFact], i: usize, expected: &CatalogView) {
    if i == facts.len() {
        let input = facts.iter().cloned().chain(facts.first().cloned());
        assert_eq!(&project_catalog(scope(), input).unwrap(), expected);
        return;
    }
    for j in i..facts.len() {
        facts.swap(i, j);
        assert_permutations(facts, i + 1, expected);
        facts.swap(i, j);
    }
}

#[test]
fn different_fields_commute_and_same_field_versions_conflict() {
    let e = work(50);
    let mut facts = vec![create(10, e, None),
        patch(11, e, id(10), Field::Title, Some(text("PC")), &[id(10)]),
        patch(12, e, id(10), Field::Author, Some(text("Author")), &[]),
        patch(13, e, id(10), Field::Title, Some(text("Phone")), &[id(10)])];
    let expected = view(&facts);
    assert_eq!(field(&expected, e, id(10), Field::Title).alternatives.len(), 2);
    assert_eq!(field(&expected, e, id(10), Field::Author).alternatives[&Some(text("Author"))], refs(&[id(12)]));
    assert_permutations(&mut facts, 0, &expected);
    facts.push(patch(14, e, id(10), Field::Title, Some(text("Resolved")), &[id(11), id(13)]));
    let resolved = view(&facts);
    assert_eq!(field(&resolved, e, id(10), Field::Title).alternatives,
        BTreeMap::from([(Some(text("Resolved")), refs(&[id(14)]))]));
    facts.push(patch(15, e, id(10), Field::Title, Some(text("Unseen")), &[id(10)]));
    let late = view(&facts);
    assert_eq!(field(&late, e, id(10), Field::Title).alternatives.len(), 2);
    assert_permutations(&mut facts, 0, &late);
}

#[test]
fn equal_concurrent_values_keep_provenance_and_clear_can_conflict() {
    let e = work(50);
    let mut facts = vec![create(10, e, None),
        patch(11, e, id(10), Field::Title, Some(text("same")), &[id(10)]),
        patch(12, e, id(10), Field::Title, Some(text("same")), &[id(10)])];
    assert_eq!(field(&view(&facts), e, id(10), Field::Title).alternatives,
        BTreeMap::from([(Some(text("same")), refs(&[id(11), id(12)]))]));
    facts.push(patch(13, e, id(10), Field::Title, None, &[id(11)]));
    let expected = view(&facts);
    assert_eq!(field(&expected, e, id(10), Field::Title).alternatives,
        BTreeMap::from([(Some(text("same")), refs(&[id(12)])), (None, refs(&[id(13)]))]));
    assert_permutations(&mut facts, 0, &expected);
}

#[test]
fn stale_patch_never_restores_or_rewrites_new_generation() {
    let e = work(50);
    let mut facts = vec![create(10, e, None), delete(11, e, id(10)),
        patch(12, e, id(10), Field::Title, Some(text("stale")), &[id(10)])];
    let deleted = view(&facts);
    assert_eq!(deleted.entities[&e].visible_generation(), None);
    assert_eq!(field(&deleted, e, id(10), Field::Title).alternatives[&Some(text("stale"))], refs(&[id(12)]));
    facts.push(restore(13, e, id(10), &[id(10)], &[id(11)], "restored"));
    let expected = view(&facts);
    assert_eq!(expected.entities[&e].visible_generation(), Some(id(13)));
    assert_eq!(field(&expected, e, id(13), Field::Title).alternatives[&Some(text("restored"))], refs(&[id(13)]));
    assert_permutations(&mut facts, 0, &expected);
}

#[test]
fn concurrent_delete_suppresses_unaware_restore_until_explicit_resolution() {
    let e = work(50);
    let mut facts = vec![create(10, e, None), delete(11, e, id(10)),
        restore(12, e, id(10), &[id(10)], &[id(11)], "restored"),
        delete(13, e, id(10))];
    let blocked = view(&facts);
    assert_eq!(blocked.entities[&e].heads, refs(&[id(12)]));
    assert_eq!(blocked.entities[&e].own_visibility, OwnVisibility::DeletedOrUnresolved);
    assert_permutations(&mut facts, 0, &blocked);
    facts.push(restore(14, e, id(12), &[id(12)], &[id(11), id(13)], "resolved"));
    let expected = view(&facts);
    assert_eq!(expected.entities[&e].visible_generation(), Some(id(14)));
    assert_permutations(&mut facts, 0, &expected);
}

#[test]
fn competing_restores_require_explicit_resolution_and_late_heads_conflict() {
    let e = work(50);
    let mut facts = vec![create(10, e, None), delete(11, e, id(10)),
        restore(12, e, id(10), &[id(10)], &[id(11)], "A"),
        restore(13, e, id(10), &[id(10)], &[id(11)], "B")];
    let conflict = view(&facts);
    assert_eq!(conflict.entities[&e].own_visibility, OwnVisibility::GenerationConflict);
    assert_eq!(conflict.entities[&e].eligible_heads, refs(&[id(12), id(13)]));
    facts.push(restore(14, e, id(12), &[id(12), id(13)], &[id(11)], "chosen"));
    assert_eq!(view(&facts).entities[&e].visible_generation(), Some(id(14)));
    facts.push(restore(15, e, id(10), &[id(10)], &[id(11)], "late"));
    let expected = view(&facts);
    assert_eq!(expected.entities[&e].eligible_heads, refs(&[id(14), id(15)]));
    assert_permutations(&mut facts, 0, &expected);
}

#[test]
fn parent_visibility_is_separate_from_child_deletion() {
    let w = work(50); let a = edition(51); let b = edition(52);
    let mut facts = vec![create(10, w, None), create(11, a, Some(id(10))),
        delete(12, w, id(10)), create(13, b, Some(id(10))), delete(14, a, id(11))];
    let hidden = view(&facts);
    assert!(hidden.entities[&a].hidden_by_parent && hidden.entities[&b].hidden_by_parent);
    assert_eq!(hidden.entities[&a].own_visibility, OwnVisibility::DeletedOrUnresolved);
    assert_eq!(hidden.entities[&b].own_visibility, OwnVisibility::Visible(id(13)));
    facts.push(restore(15, w, id(10), &[id(10)], &[id(12)], "parent"));
    let expected = view(&facts);
    assert_eq!(expected.entities[&a].visible_generation(), None);
    assert!(!expected.entities[&a].hidden_by_parent);
    assert_eq!(expected.entities[&b].visible_generation(), Some(id(13)));
    assert_permutations(&mut facts, 0, &expected);
}

#[test]
fn wrong_generation_field_and_delete_references_fail_closed() {
    let a = work(50); let b = work(51);
    let base = vec![create(10, a, None), create(11, b, None), delete(12, b, id(11))];
    for wrong in [
        patch(13, a, id(11), Field::Title, Some(text("bad")), &[]),
        patch(13, a, id(10), Field::Author, Some(text("bad")), &[id(10)]),
        patch(13, a, id(10), Field::Title, Some(text("bad")), &[id(11)]),
        restore(13, a, id(10), &[id(10)], &[id(12)], "bad"),
        restore(13, a, id(11), &[id(10)], &[], "bad"),
        delete(13, a, id(11)),
        create(13, edition(52), Some(id(12))),
        create(13, a, None),
    ] {
        assert!(matches!(project_catalog(scope(), base.iter().cloned().chain([wrong])),
            Err(CatalogError::Invalid(..))));
    }
    let mut restored = base.clone();
    restored.push(restore(13, a, id(10), &[id(10)], &[], "new generation"));
    restored.push(patch(14, a, id(13), Field::Title, Some(text("bad")), &[id(10)]));
    assert!(matches!(project_catalog(scope(), restored), Err(CatalogError::Invalid(..))));
}

#[test]
fn malformed_scope_missing_cycle_equivocation_and_limits() {
    let e = work(50);
    let first = create(10, e, None);
    let mut foreign = first.clone(); foreign.scope.epoch = u(99);
    assert!(matches!(project_catalog(scope(), [foreign]), Err(CatalogError::ForeignScope(_))));
    assert!(matches!(project_catalog(scope(), [delete(11, e, id(10))]), Err(CatalogError::MissingDependency(..))));
    let a = restore(11, e, id(10), &[id(12)], &[], "A");
    let b = restore(12, e, id(10), &[id(11)], &[], "B");
    assert_eq!(project_catalog(scope(), [first.clone(), a, b]), Err(CatalogError::Cycle));
    assert!(matches!(project_catalog(scope(), [first.clone(), create(10, work(51), None)]), Err(CatalogError::Equivocation(_))));
    assert!(matches!(project_catalog(scope(), [first.clone(),
        patch(11, e, id(10), Field::Title, Some(text(&"x".repeat(MAX_METADATA_TEXT_BYTES + 1))), &[])]),
        Err(CatalogError::Invalid(..))));
    assert!(matches!(project_catalog(scope(), [first.clone(),
        patch(11, e, id(10), Field::CoverHash, Some(text("bad type")), &[])]), Err(CatalogError::Invalid(..))));
    assert_eq!(project_catalog(scope(), std::iter::repeat_n(first, MAX_CATALOG_INPUT + 1)), Err(CatalogError::Capacity));
}
