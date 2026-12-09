use homelibrary_core::{catalog::*, history::{OpId, Scope}};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn id(n: u128) -> OpId { OpId { origin: u(n), seq: 1 } }
fn scope() -> Scope { Scope { library: u(1), epoch: u(2) } }
fn work(n: u128) -> EntityId { EntityId { kind: EntityKind::Work, id: u(n) } }
fn edition(n: u128) -> EntityId { EntityId { kind: EntityKind::Edition, id: u(n) } }
fn refs(ids: &[OpId]) -> BTreeSet<OpId> { ids.iter().copied().collect() }
fn seed(title: &str) -> Fields { BTreeMap::from([(Field::Title, Value::Text(title.into()))]) }
fn fact(n: u128, event: CatalogEvent) -> CatalogFact { CatalogFact { scope: scope(), id: id(n), event } }
fn create(n: u128, entity: EntityId, parent: Option<OpId>) -> CatalogFact {
    fact(n, CatalogEvent::Create { entity, parent, fields: seed("old") })
}
fn target(entity: EntityId, generation: OpId, parent_generation: Option<OpId>) -> EditTarget {
    EditTarget { entity, generation, parent_generation }
}
fn edit(field: Field, value: Option<&str>, seen: &[OpId]) -> BTreeMap<Field, FieldPatch> {
    BTreeMap::from([(field, FieldPatch { value: value.map(|s| Value::Text(s.into())), observed: refs(seen) })])
}
fn patch(t: EditTarget, field: Field, value: Option<&str>, seen: &[OpId]) -> LocalCatalogCommand {
    LocalCatalogCommand::Patch { target: t, fields: edit(field, value, seen) }
}
fn remote_patch(n: u128, entity: EntityId, generation: OpId, field: Field, value: Option<&str>, seen: &[OpId]) -> CatalogFact {
    fact(n, CatalogEvent::Patch { entity, generation, fields: edit(field, value, seen) })
}
fn delete(n: u128, entity: EntityId, generation: OpId) -> CatalogFact {
    fact(n, CatalogEvent::Delete { entity, generation })
}
fn view(facts: &[CatalogFact]) -> CatalogView { project_catalog(scope(), facts.iter().cloned()).unwrap() }
fn prepare(facts: &[CatalogFact], n: u128, cmd: &LocalCatalogCommand) -> Result<CatalogFact, CatalogCommandError> {
    prepare_catalog_command(scope(), facts, id(n), cmd)
}
fn restore(facts: &[CatalogFact], entity: EntityId, source: OpId, parent_generation: Option<OpId>) -> LocalCatalogCommand {
    let v = view(facts);
    let e = &v.entities[&entity];
    LocalCatalogCommand::RestoreOrResolve { entity, parent_generation, expected: e.generation_context(),
        source, reviewed_versions: e.restoration_versions(source).unwrap(), fields: seed("restored") }
}
fn stale(result: Result<CatalogFact, CatalogCommandError>) {
    assert!(matches!(result, Err(CatalogCommandError::Stale(_))), "{result:?}");
}

#[test]
fn same_field_stale_rejected_but_disjoint_edit_remains_valid() {
    let e = work(50); let t = target(e, id(10), None);
    let mut facts = vec![create(10, e, None)];
    let title = patch(t, Field::Title, Some("phone"), &[id(10)]);
    let author = patch(t, Field::Author, Some("author"), &[]);
    facts.push(remote_patch(11, e, id(10), Field::Title, Some("PC"), &[id(10)]));
    stale(prepare(&facts, 12, &title));
    facts.push(prepare(&facts, 12, &author).unwrap());
    assert_eq!(view(&facts).entities[&e].generations[&id(10)].fields[&Field::Title].version_ids(), refs(&[id(11)]));
    assert_eq!(view(&facts).entities[&e].generations[&id(10)].fields[&Field::Author].version_ids(), refs(&[id(12)]));
}

#[test]
fn resolution_requires_all_exact_ids_including_equal_values_and_clears() {
    let e = work(50); let t = target(e, id(10), None);
    let mut facts = vec![create(10, e, None),
        remote_patch(11, e, id(10), Field::Title, Some("same"), &[id(10)]),
        remote_patch(12, e, id(10), Field::Title, Some("same"), &[id(10)])];
    stale(prepare(&facts, 13, &patch(t, Field::Title, None, &[id(11)])));
    facts.push(prepare(&facts, 13, &patch(t, Field::Title, None, &[id(11), id(12)])).unwrap());
    stale(prepare(&facts, 14, &patch(t, Field::Title, Some("new"), &[])));
    let next = prepare(&facts, 14, &patch(t, Field::Title, Some("new"), &[id(13)])).unwrap();
    facts.push(next);
    assert_eq!(view(&facts).entities[&e].generations[&id(10)].fields[&Field::Title].alternatives,
        BTreeMap::from([(Some(Value::Text("new".into())), refs(&[id(14)]))]));
}

#[test]
fn multi_field_patch_is_all_or_nothing_and_malformed_values_fail() {
    let e = work(50); let t = target(e, id(10), None);
    let mut facts = vec![create(10, e, None), remote_patch(11, e, id(10), Field::Title, Some("new"), &[id(10)])];
    let mut fields = edit(Field::Title, Some("stale"), &[id(10)]);
    fields.extend(edit(Field::Author, Some("new author"), &[]));
    stale(prepare(&facts, 12, &LocalCatalogCommand::Patch { target: t, fields: fields.clone() }));
    assert!(!view(&facts).entities[&e].generations[&id(10)].fields.contains_key(&Field::Author));
    fields.get_mut(&Field::Title).unwrap().observed = refs(&[id(11)]);
    facts.push(prepare(&facts, 12, &LocalCatalogCommand::Patch { target: t, fields }).unwrap());
    assert!(matches!(prepare(&facts, 13, &patch(t, Field::CoverHash, Some("wrong type"), &[])),
        Err(CatalogCommandError::Projection(CatalogError::Invalid(..)))));
    assert!(matches!(prepare(&facts, 13, &LocalCatalogCommand::Patch { target: t, fields: BTreeMap::new() }),
        Err(CatalogCommandError::Projection(CatalogError::Invalid(..)))));
}

#[test]
fn old_generation_patch_delete_and_duplicate_creation_are_rejected_after_restore() {
    let e = work(50); let t = target(e, id(10), None);
    let mut facts = vec![create(10, e, None)];
    let d = LocalCatalogCommand::Delete { target: t, expected: view(&facts).entities[&e].generation_context() };
    facts.push(prepare(&facts, 11, &d).unwrap());
    stale(prepare(&facts, 12, &patch(t, Field::Title, Some("old"), &[id(10)])));
    stale(prepare(&facts, 12, &LocalCatalogCommand::Create { entity: e, parent: None, fields: seed("duplicate") }));
    let r = restore(&facts, e, id(10), None);
    facts.push(prepare(&facts, 12, &r).unwrap());
    stale(prepare(&facts, 13, &d));
    stale(prepare(&facts, 13, &patch(t, Field::Title, Some("old"), &[id(10)])));
    // A genuinely historical remote patch is still admissible, but stays on its old generation.
    facts.push(remote_patch(13, e, id(10), Field::Title, Some("old"), &[id(10)]));
    assert_eq!(view(&facts).entities[&e].visible_generation(), Some(id(12)));
}

#[test]
fn parent_visibility_and_generation_fence_child_commands() {
    let w = work(50); let e = edition(51); let new = edition(52);
    let mut facts = vec![create(10, w, None), create(11, e, Some(id(10)))];
    let cmd = LocalCatalogCommand::Create { entity: new, parent: Some(ParentContext { work: w, generation: id(10) }), fields: seed("new") };
    let old_target = target(e, id(11), Some(id(10)));
    let p = patch(old_target, Field::Title, Some("new"), &[id(11)]);
    facts.push(delete(12, w, id(10)));
    stale(prepare(&facts, 13, &cmd));
    stale(prepare(&facts, 13, &p));
    let r = restore(&facts, w, id(10), None);
    facts.push(prepare(&facts, 13, &r).unwrap());
    stale(prepare(&facts, 14, &cmd));
    stale(prepare(&facts, 14, &p));
    let cmd = LocalCatalogCommand::Create { entity: new, parent: Some(ParentContext { work: w, generation: id(13) }), fields: seed("new") };
    let created = prepare(&facts, 14, &cmd).unwrap();
    assert!(matches!(created.event, CatalogEvent::Create { parent: Some(p), .. } if p == id(10)));
    assert!(prepare(&facts, 15, &patch(target(e, id(11), Some(id(13))), Field::Title, Some("new"), &[id(11)])).is_ok());
}

#[test]
fn restore_rejects_unseen_delete_and_reviewed_source_changes() {
    let e = work(50);
    let mut facts = vec![create(10, e, None), delete(11, e, id(10))];
    let old = restore(&facts, e, id(10), None);
    facts.push(delete(12, e, id(10)));
    stale(prepare(&facts, 13, &old));
    let old = restore(&facts, e, id(10), None);
    facts.push(remote_patch(13, e, id(10), Field::Title, Some("late old edit"), &[id(10)]));
    stale(prepare(&facts, 14, &old));
    let refreshed = restore(&facts, e, id(10), None);
    facts.push(prepare(&facts, 14, &refreshed).unwrap());
    assert_eq!(view(&facts).entities[&e].visible_generation(), Some(id(14)));
}

#[test]
fn resolve_requires_all_heads_and_reviewed_versions_of_other_heads() {
    let e = work(50);
    let mut facts = vec![create(10, e, None), delete(11, e, id(10))];
    let r = restore(&facts, e, id(10), None);
    let a = prepare(&facts, 12, &r).unwrap();
    let b = prepare(&facts, 13, &r).unwrap();
    facts.push(a);
    stale(prepare(&facts, 14, &r));
    facts.push(b);
    let resolution = restore(&facts, e, id(12), None);
    facts.push(remote_patch(14, e, id(13), Field::Author, Some("unseen"), &[]));
    stale(prepare(&facts, 15, &resolution));
    let refreshed = restore(&facts, e, id(12), None);
    facts.push(prepare(&facts, 15, &refreshed).unwrap());
    assert_eq!(view(&facts).entities[&e].visible_generation(), Some(id(15)));
}

#[test]
fn healthy_restore_bad_source_and_wrong_parent_are_rejected() {
    let e = work(50); let other = work(51);
    let mut facts = vec![create(10, e, None), create(11, other, None)];
    assert!(matches!(prepare(&facts, 12, &restore(&facts, e, id(10), None)),
        Err(CatalogCommandError::Invalid(_))));
    facts.push(delete(12, e, id(10)));
    let mut cmd = restore(&facts, e, id(10), None);
    if let LocalCatalogCommand::RestoreOrResolve { source, .. } = &mut cmd { *source = id(11); }
    assert!(matches!(prepare(&facts, 13, &cmd), Err(CatalogCommandError::Invalid(_))));
    assert!(matches!(prepare(&facts, 13, &LocalCatalogCommand::Create { entity: edition(52), parent: None, fields: seed("bad") }),
        Err(CatalogCommandError::Invalid(_))));
}

#[test]
fn delete_revalidates_heads_but_not_unrelated_metadata() {
    let e = work(50); let mut facts = vec![create(10, e, None)];
    let cmd = LocalCatalogCommand::Delete { target: target(e, id(10), None), expected: view(&facts).entities[&e].generation_context() };
    facts.push(remote_patch(11, e, id(10), Field::Author, Some("independent"), &[]));
    assert!(prepare(&facts, 12, &cmd).is_ok());
    // An effective new generation with no delete history may arrive from a
    // historical external producer. This changes the observed target context.
    facts.push(fact(12, CatalogEvent::NewGeneration { entity: e, parents: refs(&[id(10)]),
        acknowledged_deletes: BTreeSet::new(), source: id(10), fields: seed("new") }));
    stale(prepare(&facts, 13, &cmd));
}

#[test]
fn tentative_id_is_not_reused_or_allocated_by_preparation() {
    let e = work(50); let mut first = create(10, e, None);
    first.id.seq = 5;
    let t = target(e, first.id, None);
    let cmd = patch(t, Field::Title, Some("new"), &[first.id]);
    let facts = [first];
    for seq in [4, 5] {
        assert_eq!(prepare_catalog_command(scope(), &facts, OpId { origin: u(10), seq }, &cmd),
            Err(CatalogCommandError::StaleOperationId));
    }
    let next = OpId { origin: u(10), seq: 7 };
    let a = prepare_catalog_command(scope(), &facts, next, &cmd).unwrap();
    let b = prepare_catalog_command(scope(), &facts, next, &cmd).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.id, next);
    assert_eq!(facts.len(), 1);
}
