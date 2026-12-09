use homelibrary_core::{catalog::*, history::*, mixed_journal::*};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn key(origin: u128, seq: u64) -> OpId { OpId { origin: u(origin), seq } }
fn scope() -> Scope { Scope { library: u(1), epoch: u(2) } }
fn work(n: u128) -> EntityId { EntityId { kind: EntityKind::Work, id: u(n) } }
fn title(s: &str) -> Fields { BTreeMap::from([(Field::Title, Value::Text(s.into()))]) }
fn catalog(id: OpId, event: CatalogEvent) -> MixedOperation {
    MixedOperation::Catalog(CatalogEnvelope { schema: CATALOG_ENVELOPE_SCHEMA,
        fact: CatalogFact { scope: scope(), id, event }, delivery: BTreeMap::new() })
}
fn create(id: OpId, e: EntityId) -> MixedOperation {
    catalog(id, CatalogEvent::Create { entity: e, parent: None, fields: title("old") })
}
fn patch(id: OpId, e: EntityId, generation: OpId, fields: BTreeMap<Field, FieldPatch>) -> MixedOperation {
    catalog(id, CatalogEvent::Patch { entity: e, generation, fields })
}
fn field(value: &str, observed: &[OpId]) -> FieldPatch {
    FieldPatch { value: Some(Value::Text(value.into())), observed: observed.iter().copied().collect() }
}
fn run(id: OpId) -> Operation {
    Operation { scope: scope(), id, schema: OP_SCHEMA, delivery: BTreeMap::new(),
        event: Event::RunStarted { profile: u(100), run: u(101), kind: RunKind::Initial,
            space: TextSpace { edition: u(102), resource_hash: [1;32], byte_len: 100 } } }
}
fn pos(id: OpId, run_start: OpId, offset: u64, supersedes: Option<OpId>) -> Operation {
    Operation { scope: scope(), id, schema: OP_SCHEMA, delivery: BTreeMap::new(),
        event: Event::PositionRecorded { run_start, session: u(103), byte_offset: offset,
            kind: PositionKind::Active, supersedes } }
}
fn mix(ops: &[MixedOperation]) -> MixedReplay {
    replay_mixed(scope(), ops.iter().cloned()).unwrap()
}
fn permutations(ops: &mut [MixedOperation], at: usize, expected: &MixedReplay) {
    if at == ops.len() {
        assert_eq!(&replay_mixed(scope(), ops.iter().cloned().chain(ops.first().cloned())).unwrap(), expected);
        return;
    }
    for i in at..ops.len() {
        ops.swap(at,i); permutations(ops,at+1,expected); ops.swap(at,i);
    }
}

#[test]
fn one_origin_stream_interleaves_catalog_and_history_without_false_gaps() {
    let a = key(10,1); let b = key(10,2); let c = key(10,3); let d = key(10,4); let e = key(10,5);
    let entity = work(50);
    let mut ops = vec![create(a,entity), run(b).into(),
        patch(c,entity,a,BTreeMap::from([(Field::Title,field("new",&[a]))])),
        pos(d,b,40,None).into(), pos(e,b,55,Some(d)).into()];
    let result = mix(&ops);
    assert!(result.is_complete());
    assert_eq!(result.frontier()[&u(10)],5);
    assert_eq!(result.accepted().len(),5);
    assert_eq!(result.catalog().unwrap().entities[&entity].generations[&a].fields[&Field::Title].version_ids(),BTreeSet::from([c]));
    assert_eq!(result.history(b).unwrap().recommendation,Recommendation::Auto{candidate:e,byte_offset:55,reason:ResumeReason::SingleActive});
    permutations(&mut ops,0,&result);
    let filtered = ops.iter().filter_map(|op| match op { MixedOperation::History(h) => Some(h.clone()), _=>None });
    assert!(replay(scope(),filtered).unwrap().accepted.is_empty());
}

#[test]
fn missing_cross_domain_predecessor_blocks_both_domains_then_recovers() {
    let a=key(10,1); let b=key(10,2); let c=key(10,3); let d=key(10,4);
    let mut ops=vec![run(a).into(),pos(c,a,20,None).into(),create(d,work(51))];
    let partial=mix(&ops);
    assert_eq!(partial.frontier()[&u(10)],1);
    assert_eq!(partial.pending()[&c],BTreeSet::from([b]));
    assert_eq!(partial.pending()[&d],BTreeSet::from([c]));
    assert!(partial.catalog().is_none());
    assert_eq!(partial.history(a).unwrap().recommendation,Recommendation::Incomplete);
    ops.push(create(b,work(50)));
    assert_eq!(mix(&ops).frontier()[&u(10)],4);
}

#[test]
fn transport_delivery_may_cross_domains_without_becoming_semantic_reference() {
    let a=key(10,1); let b=key(20,1); let c=key(30,1);
    let mut h=run(b);h.delivery.insert(a.origin,a.seq);
    let mut cat=create(c,work(51));
    if let MixedOperation::Catalog(op)=&mut cat { op.delivery.insert(b.origin,b.seq); }
    let ops=vec![cat,h.into(),create(a,work(50))];
    assert!(mix(&ops).is_complete());
    assert_eq!(mix(&ops).catalog().unwrap().entities.len(),2);
}

#[test]
fn semantic_cross_domain_references_reject_without_panicking() {
    let a=key(10,1);let b=key(20,1);let c=key(20,2);let d=key(30,1);
    let ops=vec![create(a,work(50)),pos(b,a,20,None).into(),run(c).into(),
        catalog(d,CatalogEvent::Delete{entity:work(50),generation:b})];
    // d depends on rejected b, and therefore stays pending rather than
    // treating mere existence of its referenced envelope as acceptance.
    let result=mix(&ops);
    assert_eq!(result.rejected()[&b],MixedRejection::CrossDomainReference);
    assert_eq!(result.pending()[&c],BTreeSet::from([b]));
    assert_eq!(result.pending()[&d],BTreeSet::from([b]));
    let r=key(40,1);let p=key(50,1);
    let result=mix(&[run(r).into(),catalog(p,CatalogEvent::Delete{entity:work(50),generation:r})]);
    assert_eq!(result.rejected()[&p],MixedRejection::CrossDomainReference);
}

#[test]
fn invalid_multi_field_catalog_fact_is_atomic_and_does_not_release_waiters() {
    let a=key(10,1);let b=key(20,1);let c=key(20,2);let d=key(30,1);
    let e=work(50);
    let mut fields=BTreeMap::from([(Field::Title,field("bad",&[a]))]);
    fields.insert(Field::Author,field("invalid author reference",&[a]));
    let ops=vec![create(a,e),patch(b,e,a,fields),run(c).into(),run(d).into()];
    let result=mix(&ops);
    assert!(matches!(result.rejected()[&b],MixedRejection::Catalog(CatalogError::Invalid(..))));
    assert!(result.pending().contains_key(&c));
    assert!(result.accepted().contains_key(&d));
    assert!(result.catalog().is_none());
    // An independent patch that references the rejected version cannot
    // become accepted. Valid independent field edits still can.
    let mut ops=ops;
    let f=key(40,1);
    ops.push(patch(f,e,a,BTreeMap::from([(Field::Title,field("valid",&[a]))])));
    assert!(mix(&ops).accepted().contains_key(&f));
}

#[test]
fn history_only_replay_and_projection_match_legacy() {
    let a=key(10,1);let b=key(10,2);let c=key(10,3);let d=key(20,1);
    let ops=vec![run(a),pos(b,a,15,None),pos(c,a,200,Some(b)),pos(d,a,30,None)];
    let legacy=replay(scope(),ops.clone()).unwrap();
    let mixed=replay_mixed(scope(),ops.clone().into_iter().map(MixedOperation::from)).unwrap();
    assert_eq!(mixed.frontier(),&legacy.frontier);
    assert_eq!(mixed.pending(),&legacy.pending);
    assert_eq!(mixed.accepted().len(),legacy.accepted.len());
    for (id, reason) in legacy.rejected { assert_eq!(mixed.rejected()[&id],MixedRejection::History(reason)); }
    assert_eq!(mixed.history(a).unwrap(),project_history(scope(),ops,a).unwrap());
}

#[test]
fn competing_creation_quarantines_all_even_when_one_is_pending_and_order_changes() {
    let a=create(key(10,1),work(50));let b=create(key(20,2),work(50));
    let state=mix(&[a.clone(),b.clone()]);
    assert_eq!(state,mix(&[b,a]));
    let report=state.collision_report().unwrap();
    let roots=BTreeSet::from([key(10,1),key(20,2)]);
    assert_eq!(report.creations()[&work(50)],roots);
    assert_eq!(report.blocked(),&roots);
    assert_eq!(state.rejected()[&key(10,1)],MixedRejection::CompetingCreation(work(50)));
    assert_eq!(state.pending()[&key(20,2)],BTreeSet::from([key(20,1)]));
    assert!(state.frontier().is_empty()&&state.catalog().is_none());
}

#[test]
fn cross_domain_identity_collision_and_envelope_errors_fail_closed() {
    let a=key(10,1);
    assert_eq!(replay_mixed(scope(),[create(a,work(50)),run(a).into()]),Err(MixedError::Equivocation(a)));
    let mut op=create(a,work(50));
    if let MixedOperation::Catalog(c)=&mut op { c.schema=99; }
    assert_eq!(replay_mixed(scope(),[op]),Err(MixedError::UnsupportedCatalog(a,99)));
    let mut op=create(a,work(50));
    if let MixedOperation::Catalog(c)=&mut op { c.delivery.insert(a.origin,a.seq); }
    assert!(matches!(replay_mixed(scope(),[op]),Err(MixedError::InvalidCatalog(..))));
    let op=create(a,work(50));
    assert_eq!(replay_mixed(scope(),std::iter::repeat_n(op,MAX_MIXED_INPUT+1)),Err(MixedError::Capacity));
}

#[test]
fn catalog_only_complete_projection_matches_reference() {
    let e=work(50);let a=key(10,1);let b=key(10,2);let c=key(20,1);
    let ops=vec![create(a,e),patch(b,e,a,BTreeMap::from([(Field::Title,field("pc",&[a]))])),
        catalog(c,CatalogEvent::Delete{entity:e,generation:a})];
    let standalone=project_catalog(scope(),ops.iter().filter_map(|op|match op {
        MixedOperation::Catalog(c)=>Some(c.fact.clone()),_=>None})).unwrap();
    assert_eq!(mix(&ops).catalog(),Some(&standalone));
}

#[test]
fn cross_domain_delivery_cycle_stays_pending_without_fake_frontier() {
    let a=key(10,1);let b=key(20,1);
    let mut h=run(a);h.delivery.insert(b.origin,b.seq);
    let mut c=create(b,work(50));
    if let MixedOperation::Catalog(c)=&mut c { c.delivery.insert(a.origin,a.seq); }
    let r=mix(&[h.into(),c]);
    assert!(r.accepted().is_empty() && r.frontier().is_empty());
    assert_eq!(r.pending()[&a],BTreeSet::from([b]));
    assert_eq!(r.pending()[&b],BTreeSet::from([a]));
    assert!(r.catalog().is_none());
}

#[test]
fn shadow_refresh_retracts_accepted_and_rejected_descendants_of_late_collision(){
    let a=key(10,1);let p=key(10,2);let child=key(20,1);let r=key(30,1);
    let invalid=key(30,2);let tail=key(30,3);let other=key(90,1);let rival=key(5,2);
    let entity=work(50);let mut h=run(r);h.delivery.insert(child.origin,child.seq);
    let mut ops=vec![create(a,entity),patch(p,entity,a,BTreeMap::from([(Field::Title,field("edited",&[a]))])),
        catalog(child,CatalogEvent::Create{entity:EntityId{kind:EntityKind::Edition,id:u(51)},parent:Some(a),fields:title("edition")}),
        h.into(),pos(invalid,r,200,None).into(),pos(tail,r,20,None).into(),run(other).into()];
    let mut shadow=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    assert!(shadow.state().accepted().contains_key(&r));
    assert!(shadow.state().rejected().contains_key(&invalid));
    ops.push(create(rival,entity)); // rival is itself pending on seq=1.
    let update=shadow.refresh(ops.clone()).unwrap();
    assert_eq!(update.affected,BTreeSet::from([a,p,child,r,invalid,tail,rival]));
    assert_eq!(update.retracted,BTreeSet::from([a,p,child,r]));
    assert_eq!(update.evaluated,1);assert!(update.newly_accepted.is_empty());
    assert!(shadow.state().pending().contains_key(&invalid));
    assert!(!shadow.state().rejected().contains_key(&invalid));
    assert!(shadow.state().accepted().contains_key(&other));
    assert_eq!(shadow.state(),&mix(&ops));
    ops.push(create(key(5,1),work(99)));
    let update=shadow.refresh(ops.clone()).unwrap();
    assert_eq!(update.affected,BTreeSet::from([key(5,1),rival]));
    assert_eq!(update.newly_accepted,BTreeSet::from([key(5,1)]));
    assert!(matches!(shadow.state().rejected()[&rival],MixedRejection::CompetingCreation(_)));
    assert_eq!(shadow.state(),&mix(&ops));
}

#[test]
fn shadow_refresh_matches_reference_across_arrival_permutations_and_cycle(){
    let a=key(10,1);let b=key(10,2);let r=key(20,1);let p=key(20,2);
    let d=key(30,1);let e=key(40,1);
    let mut h=run(r);h.delivery.insert(b.origin,b.seq);
    let mut x=run(d);x.delivery.insert(e.origin,e.seq);
    let mut y=run(e);y.delivery.insert(d.origin,d.seq);
    let mut ops=vec![create(a,work(1)),patch(b,work(1),a,BTreeMap::from([(Field::Title,field("new",&[a]))])),
        h.into(),pos(p,r,30,None).into(),x.into(),y.into()];
    fn visit(ops:&mut [MixedOperation],at:usize){
        if at==ops.len(){
            let mut s=ShadowReplay::bootstrap(scope(),[]).unwrap();
            let mut prefix=Vec::new();
            for op in ops.iter(){
                prefix.push(op.clone());
                let update=s.refresh(prefix.iter().cloned().chain([op.clone()])).unwrap();
                assert_eq!(update.inserted,1);
                assert_eq!(s.state(),&mix(&prefix));
            }
            assert_eq!(s.state().pending().len(),2);
            let update=s.refresh(prefix).unwrap();assert_eq!(update.evaluated,0);
            assert!(update.affected.is_empty());
            return;
        }
        for i in at..ops.len(){ops.swap(at,i);visit(ops,at+1);ops.swap(at,i);}
    }
    visit(&mut ops,0);
}

#[test]
fn shadow_reuses_unaffected_statuses_but_rebuilds_catalog_visibility(){
    let a=key(10,1);let child=key(20,1);let delete=key(30,1);let restore=key(40,1);
    let entity=work(1);let edition=EntityId{kind:EntityKind::Edition,id:u(2)};
    let mut ops=vec![create(a,entity),catalog(child,CatalogEvent::Create{entity:edition,parent:Some(a),fields:title("child")}),
        run(key(90,1)).into()];
    let mut s=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    ops.push(catalog(delete,CatalogEvent::Delete{entity,generation:a}));
    let update=s.refresh(ops.clone()).unwrap();
    assert_eq!(update.affected,BTreeSet::from([delete]));
    assert_eq!(update.evaluated,1);assert_eq!(update.reseeded_catalog,0);
    assert_eq!(update.rebuilt_entities,BTreeSet::from([entity]));
    assert_eq!(update.projected_catalog_facts,2);
    assert_eq!(update.parent_visibility_changed,BTreeSet::from([edition]));
    assert!(s.state().catalog().unwrap().entities[&edition].hidden_by_parent);
    ops.push(catalog(restore,CatalogEvent::NewGeneration{entity,parents:BTreeSet::from([a]),
        acknowledged_deletes:BTreeSet::from([delete]),source:a,fields:title("restored")}));
    let update=s.refresh(ops.clone()).unwrap();
    assert_eq!(update.affected,BTreeSet::from([restore]));
    assert_eq!(update.rebuilt_entities,BTreeSet::from([entity]));
    assert_eq!(update.parent_visibility_changed,BTreeSet::from([edition]));
    assert!(!s.state().catalog().unwrap().entities[&edition].hidden_by_parent);
    assert_eq!(s.state(),&mix(&ops));
}
#[test]
fn shadow_failed_refresh_is_atomic_and_legacy_transition_is_checked(){
    let a=key(10,1);let b=key(10,2);let c=key(10,3);let mut ops=vec![run(a).into(),pos(b,a,50,None).into()];
    let mut s=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    let previous=s.state().clone();
    assert!(matches!(s.refresh([run(a).into()]),Err(ShadowReplayError::SourceChanged(id)) if id==b));
    assert!(matches!(s.refresh([run(a).into(),pos(b,a,60,None).into()]),Err(ShadowReplayError::SourceChanged(id)) if id==b));
    assert!(matches!(s.refresh(ops.iter().cloned().chain([pos(b,a,60,None).into()])),
        Err(ShadowReplayError::Replay(MixedError::Equivocation(id))) if id==b));
    assert_eq!(s.state(),&previous);
    ops.push(create(c,work(1)));
    assert_eq!(s.refresh(ops.clone()).unwrap().affected,BTreeSet::from([c]));
    assert_eq!(s.state(),&mix(&ops));
    let before=s.state().clone();
    let overflow=(0..MAX_MIXED_OPERATIONS).map(|i|create(key(100+i as u128,1),work(100+i as u128)));
    assert!(matches!(s.refresh(ops.iter().cloned().chain(overflow)),Err(ShadowReplayError::Replay(MixedError::Capacity))));
    assert_eq!(s.state(),&before);
}

#[test]
fn shadow_entity_local_rebuild_preserves_historical_versions_and_retracts_a_clear(){
    let e=work(50);let a=key(10,1);let p=key(20,1);let q=key(30,1);
    let cause=key(40,1);let clear=key(40,2);let rival=key(5,1);
    let mut ops=vec![create(a,e),patch(p,e,a,BTreeMap::from([(Field::Title,field("same",&[a]))])),
        patch(q,e,a,BTreeMap::from([(Field::Title,field("same",&[a]))])),create(cause,work(51)),
        patch(clear,e,a,BTreeMap::from([(Field::Title,FieldPatch{value:None,observed:BTreeSet::from([p,q])})])),
        create(key(90,1),work(99))];
    let mut shadow=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    assert_eq!(shadow.state().catalog().unwrap().entities[&e].generations[&a].fields[&Field::Title].alternatives,
        BTreeMap::from([(None,BTreeSet::from([clear]))]));
    ops.push(create(rival,work(51)));
    let update=shadow.refresh(ops.clone()).unwrap();
    assert_eq!(update.retracted,BTreeSet::from([cause,clear]));
    assert_eq!(update.rebuilt_entities,BTreeSet::from([e,work(51)]));
    assert_eq!(update.projected_catalog_facts,3);
    assert_eq!(shadow.state().diagnostic_catalog().entities[&e].generations[&a].fields[&Field::Title].alternatives,
        BTreeMap::from([(Some(Value::Text("same".into())),BTreeSet::from([p,q]))]));
    // An observed superseded seed is still a valid historical version.
    let late=key(60,1);
    ops.push(patch(late,e,a,BTreeMap::from([(Field::Title,field("late",&[a]))])));
    let update=shadow.refresh(ops.clone()).unwrap();assert_eq!(update.rebuilt_entities,BTreeSet::from([e]));
    assert_eq!(update.projected_catalog_facts,4);
    assert!(shadow.state().accepted().contains_key(&late));assert_eq!(shadow.state(),&mix(&ops));
}
#[test]
fn shadow_exact_reference_validation_matches_catalog_reducer_rejections(){
    let a=key(10,1);let b=key(20,1);let edition=key(30,1);let delete=key(40,1);
    let e=work(1);let other=work(2);let child=EntityId{kind:EntityKind::Edition,id:u(3)};
    let mut ops=vec![create(a,e),create(b,other),
        catalog(edition,CatalogEvent::Create{entity:child,parent:Some(a),fields:title("edition")}),
        catalog(delete,CatalogEvent::Delete{entity:other,generation:b})];
    let mut s=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    let invalid=[
        patch(key(50,1),e,b,BTreeMap::from([(Field::Title,field("wrong",&[b]))])),
        patch(key(51,1),e,a,BTreeMap::from([(Field::Author,field("wrong",&[a]))])),
        catalog(key(52,1),CatalogEvent::Create{entity:EntityId{kind:EntityKind::Edition,id:u(4)},parent:Some(edition),fields:Fields::new()}),
        catalog(key(53,1),CatalogEvent::Delete{entity:e,generation:delete}),
        catalog(key(54,1),CatalogEvent::NewGeneration{entity:e,parents:BTreeSet::from([a]),acknowledged_deletes:BTreeSet::from([delete]),source:a,fields:Fields::new()}),
        catalog(key(55,1),CatalogEvent::NewGeneration{entity:e,parents:BTreeSet::from([b]),acknowledged_deletes:BTreeSet::new(),source:a,fields:Fields::new()}),
    ];
    for op in invalid{
        let id=op.id();ops.push(op);let update=s.refresh(ops.clone()).unwrap();
        assert_eq!(update.projected_catalog_facts,0);assert!(update.rebuilt_entities.is_empty());
        assert!(matches!(s.state().rejected()[&id],MixedRejection::Catalog(CatalogError::Invalid(..))));
        assert_eq!(s.state(),&mix(&ops));
    }
}
#[test]
fn shadow_run_membership_retains_exact_choices_and_global_incomplete_mask(){
    let r=key(10,1);let p=key(10,2);let q=key(20,1);let pick=key(30,1);
    let other=key(40,1);let other_pos=key(40,2);
    let mut ops=vec![run(r).into(),pos(p,r,20,None).into(),pos(q,r,30,None).into(),
        run(other).into(),pos(other_pos,other,50,None).into()];
    let mut s=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    let choice=Operation{scope:scope(),id:pick,schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::ResumeChosen{run_start:r,policy:RESUME_POLICY,candidates:BTreeSet::from([p,q]),
            selected:p,supersedes_choices:BTreeSet::new()}};
    ops.push(choice.into());let update=s.refresh(ops.clone()).unwrap();
    assert_eq!(update.changed_runs,BTreeSet::from([r]));assert_eq!(update.projected_catalog_facts,0);
    assert_eq!(s.history(r).unwrap().recommendation,Recommendation::Auto{candidate:p,byte_offset:20,reason:ResumeReason::ExplicitChoice});
    assert_eq!(s.history(r),s.state().history(r));assert_eq!(s.history(other),s.state().history(other));
    assert_eq!(s.history(p),Err(HistoryError::NotRun(p)));
    let missing=key(80,1);
    ops.push(create(key(80,2),work(80)));let update=s.refresh(ops.clone()).unwrap();
    assert!(update.changed_runs.is_empty());assert_eq!(s.history(other).unwrap().recommendation,Recommendation::Incomplete);
    assert_eq!(s.history(r),s.state().history(r));
    ops.push(create(missing,work(81)));let update=s.refresh(ops.clone()).unwrap();
    assert!(update.changed_runs.is_empty());assert_eq!(s.history(other),s.state().history(other));
    assert_eq!(s.history(r).unwrap().recommendation,Recommendation::Auto{candidate:p,byte_offset:20,reason:ResumeReason::ExplicitChoice});
}

#[test]
fn shadow_batch_parity_partitions_once_and_checks_global_recommendation_changes(){
    let mut ops=Vec::new();
    for i in 0..1000u128{ops.push(run(key(100+i,1)).into());}
    let mut shadow=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    assert!(shadow.last_profile().is_none());
    for i in 0..1000u128{
        ops.push(pos(key(100+i,2),key(100+i,1),30,None).into());
    }
    let report=shadow.refresh(ops.clone()).unwrap();
    assert_eq!(report.changed_runs.len(),1000);
    let p=shadow.last_profile().unwrap();
    assert_eq!(p.compared_runs,1000);assert_eq!(p.reference_history_scanned,2000);
    assert_eq!(p.reference_history_partitioned,2000);
    let reference=mix(&ops);
    for origin in [100,333,1099]{
        assert_eq!(shadow.history(key(origin,1)),reference.history(key(origin,1)));
    }
    // A missing unrelated fact changes the global mask, not run membership.
    ops.push(create(key(5,2),work(50)));
    let report=shadow.refresh(ops.clone()).unwrap();assert!(report.changed_runs.is_empty());
    let p=shadow.last_profile().unwrap();
    assert_eq!(p.compared_runs,1000);assert_eq!(p.reference_history_scanned,2000);
    assert_eq!(shadow.history(key(1099,1)).unwrap().recommendation,Recommendation::Incomplete);
    ops.push(create(key(5,1),work(51)));shadow.refresh(ops.clone()).unwrap();
    let p=shadow.last_profile().unwrap();
    assert_eq!(p.compared_runs,1000);assert_eq!(p.reference_history_scanned,2002);
    assert_eq!(p.reference_history_partitioned,2000);
    assert_eq!(shadow.history(key(1099,1)),mix(&ops).history(key(1099,1)));
    let previous=p.total;
    assert!(shadow.refresh(ops[..1000].iter().cloned()).is_err());
    assert_eq!(shadow.last_profile().unwrap().total,previous);
    let report=shadow.refresh(ops).unwrap();assert_eq!(report.inserted,0);
    let p=shadow.last_profile().unwrap();
    assert_eq!(p.compared_runs,0);assert_eq!(p.reference_history_scanned,0);
}

#[test]
fn shadow_batch_parity_checks_removed_run_and_surviving_choice_on_collision(){
    let a=key(10,1);let r=key(10,2);let p=key(10,3);let other=key(20,1);
    let mut ops=vec![create(a,work(1)),run(r).into(),pos(p,r,25,None).into(),
        run(other).into(),pos(key(20,2),other,50,None).into()];
    let mut shadow=ShadowReplay::bootstrap(scope(),ops.clone()).unwrap();
    ops.push(create(key(5,1),work(1)));
    let report=shadow.refresh(ops.clone()).unwrap();
    assert_eq!(report.changed_runs,BTreeSet::from([r]));
    let profile=shadow.last_profile().unwrap();
    assert_eq!(profile.compared_runs,2);
    assert_eq!(profile.reference_history_scanned,2);
    assert_eq!(profile.reference_history_partitioned,2);
    assert_eq!(shadow.history(r),Err(HistoryError::UnknownRun(r)));
    assert_eq!(shadow.history(other),mix(&ops).history(other));
    assert_eq!(shadow.history(other).unwrap().recommendation,Recommendation::Incomplete);
}


fn exact_run(id: OpId, edition: u128, profile: u128, kind: RunKind, text: &[u8]) -> Operation {
    use sha2::{Digest,Sha256};
    Operation { scope: scope(), id, schema: OP_SCHEMA, delivery: BTreeMap::new(),
        event: Event::RunStarted { profile: u(profile), run: id.origin, kind,
            space: TextSpace { edition: u(edition), resource_hash: Sha256::digest(text).into(),
                byte_len: text.len() as u64 } } }
}

#[test]
fn shared_initial_mixed_stream_preserves_exact_run_provenance_without_false_gaps() {
    let text = "абвг".as_bytes();
    let a=key(10,2);let b=key(20,1);let p=key(10,3);let q=key(20,2);
    let r=key(30,1);
    let facts=vec![
        create(key(10,1),work(50)),
        exact_run(a,100,200,RunKind::Initial,text).into(),
        pos(p,a,2,None).into(),
        exact_run(b,101,200,RunKind::Initial,text).into(),
        pos(q,b,4,None).into(),
        exact_run(r,102,201,RunKind::Initial,text).into(),
        exact_run(key(40,1),103,200,RunKind::Reread,text).into(),
    ];
    let state=mix(&facts);
    assert!(state.is_complete());
    let shared=state.verified_initial(a,text).unwrap();
    assert_eq!(shared.runs,BTreeSet::from([a,b]));
    assert_eq!(shared.candidate_runs,BTreeMap::from([(p,a),(q,b)]));
    assert!(matches!(shared.recommendation,Recommendation::Ambiguous{..}));
    assert_eq!(state.verified_initial(b,text).unwrap(),shared);
    assert_eq!(mix(&facts.iter().rev().cloned().chain([facts[0].clone()]).collect::<Vec<_>>())
        .verified_initial(a,text).unwrap(),shared);
    assert!(matches!(state.verified_initial(key(10,1),text),Err(SharedHistoryError::History(HistoryError::NotRun(_)))));
    assert!(matches!(state.verified_initial(a,b"abcdefgh"),Err(SharedHistoryError::CoordinateMismatch)));
    assert_eq!(state.verified_initial(key(40,1),text),Err(SharedHistoryError::NotInitial));
    let filtered=facts.iter().filter_map(|op|match op{MixedOperation::History(h)=>Some(h.clone()),_=>None});
    assert!(project_verified_initial(scope(),filtered,a,text).is_err());
}

#[test]
fn shared_initial_matches_history_reference_and_rejects_superseded_invalid_boundary() {
    let text="абвг".as_bytes();let a=key(10,1);let b=key(20,1);
    let facts=vec![exact_run(a,100,200,RunKind::Initial,text),
        exact_run(b,101,200,RunKind::Initial,text),pos(key(10,2),a,2,None),pos(key(20,2),b,4,None)];
    let expected=project_verified_initial(scope(),facts.clone(),a,text).unwrap();
    let state=replay_mixed(scope(),facts.clone().into_iter().map(MixedOperation::from)).unwrap();
    assert_eq!(state.verified_initial(a,text).unwrap(),expected);
    let mut invalid=facts;invalid.push(pos(key(10,3),a,3,Some(key(10,2))));
    invalid.push(pos(key(10,4),a,6,Some(key(10,3))));
    let state=replay_mixed(scope(),invalid.into_iter().map(MixedOperation::from)).unwrap();
    assert!(state.is_complete());
    assert_eq!(state.verified_initial(a,text),Err(SharedHistoryError::InvalidBoundary(key(10,3))));
}

#[test]
fn shared_initial_global_pending_rejection_and_collision_disable_auto() {
    let text=b"abcdefgh";let a=key(10,1);let p=key(10,2);let entity=work(50);
    let mut facts=vec![exact_run(a,100,200,RunKind::Initial,text).into(),
        pos(p,a,4,None).into(),create(key(20,1),entity)];
    assert!(matches!(mix(&facts).verified_initial(a,text).unwrap().recommendation,Recommendation::Auto{..}));
    let mut pending=facts.clone();pending.push(create(key(30,2),work(51)));
    assert_eq!(mix(&pending).verified_initial(a,text).unwrap().recommendation,Recommendation::Incomplete);
    let mut rejected=facts.clone();rejected.push(pos(key(30,1),a,99,None).into());
    assert_eq!(mix(&rejected).verified_initial(a,text).unwrap().recommendation,Recommendation::Incomplete);
    facts.push(create(key(40,1),entity));
    let state=mix(&facts);
    assert!(state.collision_report().is_some());
    let shared=state.verified_initial(a,text).unwrap();
    assert_eq!(shared.recommendation,Recommendation::Incomplete);
    assert_eq!(shared.candidate_runs,BTreeMap::from([(p,a)]));
}

#[test]
fn shared_initial_mixed_class_capacity_is_not_silently_truncated() {
    let text=b"abcdefgh";
    let mut facts=vec![create(key(99,1),work(50))];
    for i in 1..=MAX_SHARED_RUNS {
        facts.push(exact_run(key(1000+i as u128,1),2000+i as u128,200,RunKind::Initial,text).into());
    }
    let anchor=key(1001,1);
    assert_eq!(mix(&facts).verified_initial(anchor,text).unwrap().runs.len(),MAX_SHARED_RUNS);
    facts.push(exact_run(key(9999,1),9999,200,RunKind::Initial,text).into());
    assert_eq!(mix(&facts).verified_initial(anchor,text),Err(SharedHistoryError::Capacity));
}


#[test]
fn shared_choice_context_is_anchor_independent_and_rejects_late_evidence(){
    let text=b"abcdefgh";
    let a=key(10,2);let b=key(20,1);let p=key(10,3);let q=key(20,2);
    let facts=vec![create(key(10,1),work(50)),
        exact_run(a,100,200,RunKind::Initial,text).into(),
        pos(p,a,2,None).into(),
        exact_run(b,101,200,RunKind::Initial,text).into(),
        pos(q,b,4,None).into()];
    let state=mix(&facts);let view=state.verified_initial(a,text).unwrap();
    let expected=view.choice_context();
    assert_eq!(expected,state.verified_initial(b,text).unwrap().choice_context());
    assert_eq!(expected.candidates,BTreeSet::from([p,q]));
    let intent=view.prepare_shared_choice(&expected,p).unwrap();
    assert_eq!(intent.selected,p);assert_eq!(intent.context,expected);
    assert!(matches!(view.recommendation,Recommendation::Ambiguous{..}));
    assert_eq!(view.prepare_shared_choice(&expected,a),Err(SharedChoiceError::UnknownCandidate));

    let mut late=facts.clone();
    late.push(exact_run(key(30,1),102,200,RunKind::Initial,text).into());
    let current=mix(&late).verified_initial(a,text).unwrap();
    assert_eq!(current.choice_context().candidates,expected.candidates);
    assert_eq!(current.prepare_shared_choice(&expected,p),Err(SharedChoiceError::Stale));
    let mut late=facts.clone();
    late.push(pos(key(20,3),b,6,Some(q)).into());
    assert_eq!(mix(&late).verified_initial(a,text).unwrap().prepare_shared_choice(&expected,p),
        Err(SharedChoiceError::Stale));
    // A changed exact-run choice also invalidates a shared dialog.
    let mut choice=pos(key(20,3),b,6,None);
    choice.event=Event::ResumeChosen{run_start:b,policy:RESUME_POLICY,
        candidates:BTreeSet::from([q]),selected:q,supersedes_choices:BTreeSet::new()};
    let mut late=facts.clone();late.push(choice.into());
    let current=mix(&late).verified_initial(a,text).unwrap();
    assert_eq!(current.choice_context().local_choices,BTreeSet::from([key(20,3)]));
    assert_eq!(current.prepare_shared_choice(&expected,p),Err(SharedChoiceError::Stale));
    let mut pending=facts;pending.push(create(key(90,2),work(51)));
    assert_eq!(mix(&pending).verified_initial(a,text).unwrap().prepare_shared_choice(&expected,p),
        Err(SharedChoiceError::Incomplete));
    let mut foreign=expected.clone();foreign.scope.epoch=u(900);
    assert_eq!(view.prepare_shared_choice(&foreign,p),Err(SharedChoiceError::Stale));
}

#[test]
fn shared_choice_preflight_refuses_oversized_context_without_truncating_heads(){
    let text=b"abcdefgh";let a=key(10,1);
    let mut facts=vec![exact_run(a,100,200,RunKind::Initial,text).into()];
    for i in 1..=MAX_CHOICE_REFERENCES+1{
        facts.push(pos(key(1000+i as u128,1),a,4,None).into());
    }
    let view=mix(&facts).verified_initial(a,text).unwrap();
    let context=view.choice_context();
    assert_eq!(context.candidates.len(),MAX_CHOICE_REFERENCES+1);
    assert_eq!(view.prepare_shared_choice(&context,key(1001,1)),Err(SharedChoiceError::Capacity));
}


fn shared_event(id:OpId,intent:&SharedChoiceIntent)->MixedOperation{
    Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event:intent.event()}.into()
}

#[test]
fn shared_choices_converge_and_late_heads_invalidate_applicability_not_history(){
    let text=b"abcdefgh";
    let a=key(10,2);let b=key(20,1);let p=key(10,3);let q=key(20,2);
    let mut facts=vec![create(key(10,1),work(50)),
        exact_run(a,100,200,RunKind::Initial,text).into(),pos(p,a,2,None).into(),
        exact_run(b,101,200,RunKind::Initial,text).into(),pos(q,b,4,None).into()];
    let initial=mix(&facts).verified_initial(a,text).unwrap();
    let context=initial.choice_context();
    let left=initial.prepare_shared_choice(&context,p).unwrap();
    let right=initial.prepare_shared_choice(&context,q).unwrap();
    let l=key(30,1);let r=key(40,1);let agree=key(50,1);let resolve=key(60,1);
    facts.push(shared_event(l,&left));
    let state=mix(&facts);
    assert_eq!(state.verified_initial(b,text).unwrap().recommendation,
        Recommendation::Auto{candidate:p,byte_offset:2,reason:ResumeReason::ExplicitChoice});
    // Exact-run views never treat shared selection as position supersession.
    assert_eq!(state.history(b).unwrap().recommendation,
        Recommendation::Auto{candidate:q,byte_offset:4,reason:ResumeReason::SingleActive});
    facts.push(shared_event(agree,&left));
    let state=mix(&facts);let view=state.verified_initial(a,text).unwrap();
    assert_eq!(view.shared_choices,BTreeSet::from([l,agree]));
    assert_eq!(view.recommendation,Recommendation::Auto{candidate:p,byte_offset:2,reason:ResumeReason::ExplicitChoice});
    facts.push(shared_event(r,&right));
    let state=mix(&facts);let conflict=state.verified_initial(a,text).unwrap();
    assert_eq!(conflict.shared_choices,BTreeSet::from([l,r,agree]));
    assert!(matches!(conflict.recommendation,Recommendation::Ambiguous{..}));
    let intent=conflict.prepare_shared_choice(&conflict.choice_context(),q).unwrap();
    facts.push(shared_event(resolve,&intent));
    let state=mix(&facts);let resolved=state.verified_initial(a,text).unwrap();
    assert_eq!(resolved.shared_choices,BTreeSet::from([resolve]));
    assert_eq!(resolved.recommendation,Recommendation::Auto{candidate:q,byte_offset:4,reason:ResumeReason::ExplicitChoice});
    assert_eq!(resolved.candidate_runs,initial.candidate_runs);
    assert_eq!(resolved.coverage,initial.coverage);
    let mut reversed=facts.clone();reversed.reverse();reversed.push(facts[0].clone());
    assert_eq!(mix(&reversed),state);
    assert_eq!(mix(&reversed).verified_initial(b,text).unwrap(),resolved);
    let mut shadow=ShadowReplay::bootstrap(scope(),facts[..5].to_vec()).unwrap();
    shadow.refresh(facts.clone()).unwrap();
    assert_eq!(shadow.state(),&state);
    // A concurrent decision not observed by resolution reopens conflict.
    let unseen=key(70,1);
    facts.push(shared_event(unseen,&left));
    let state=mix(&facts);let view=state.verified_initial(a,text).unwrap();
    assert_eq!(view.shared_choices,BTreeSet::from([resolve,unseen]));
    assert!(matches!(view.recommendation,Recommendation::Ambiguous{..}));
    facts.push(pos(key(20,3),b,6,Some(q)).into());
    let state=mix(&facts);let view=state.verified_initial(a,text).unwrap();
    assert!(state.is_complete()&&state.accepted().contains_key(&resolve));
    assert!(view.shared_choices.is_empty());
    assert!(!view.candidate_runs.contains_key(&q));
    assert!(matches!(view.recommendation,Recommendation::Ambiguous{..}));
}

#[test]
fn shared_choice_rejects_mismatched_history_and_waits_for_missing_references(){
    let text=b"abcdefgh";let a=key(10,1);let p=key(10,2);
    let b=key(20,1);let q=key(20,2);let d=key(30,1);
    let facts=vec![exact_run(a,100,200,RunKind::Initial,text).into(),
        pos(p,a,2,None).into(),exact_run(b,101,200,RunKind::Initial,text).into(),pos(q,b,4,None).into()];
    let initial=mix(&facts).verified_initial(a,text).unwrap();
    let intent=initial.prepare_shared_choice(&initial.choice_context(),p).unwrap();
    let choice=shared_event(d,&intent);
    let mut partial=facts[..3].to_vec();partial.push(choice.clone());
    let state=mix(&partial);
    assert_eq!(state.pending()[&d],BTreeSet::from([q]));
    partial.push(facts[3].clone());
    assert!(mix(&partial).accepted().contains_key(&d));

    let mut foreign=facts.clone();
    foreign[2]=exact_run(b,101,999,RunKind::Initial,text).into();
    foreign.push(choice.clone());
    assert_eq!(mix(&foreign).rejected()[&d],MixedRejection::History(Rejection::InvalidChoice));
    let mut wrong=intent.clone();wrong.context.runs.remove(&b);
    let mut bad=facts.clone();bad.push(shared_event(d,&wrong));
    assert_eq!(mix(&bad).rejected()[&d],MixedRejection::History(Rejection::InvalidChoice));
    let mut wrong=intent.clone();wrong.context.shared_choices.insert(p);
    let mut bad=facts.clone();bad.push(shared_event(d,&wrong));
    assert_eq!(mix(&bad).rejected()[&d],MixedRejection::History(Rejection::InvalidChoice));
    let mut wrong=intent.clone();wrong.context.local_choices.insert(p);
    let mut bad=facts.clone();bad.push(shared_event(d,&wrong));
    assert_eq!(mix(&bad).rejected()[&d],MixedRejection::History(Rejection::InvalidChoice));
    let mut wrong=intent;wrong.context.candidates.insert(key(99,1));
    let mut bad=facts;bad.push(create(key(99,1),work(50)));bad.push(shared_event(d,&wrong));
    assert_eq!(mix(&bad).rejected()[&d],MixedRejection::CrossDomainReference);
}

#[test]
fn shared_choice_codec_maximum_aggregate_and_legacy_tag_compatibility(){
    let mut context=SharedChoiceContext{scope:scope(),policy:SHARED_CHOICE_POLICY,
        runs:(1..=32).map(|i|key(100+i,1)).collect(),
        candidates:(1..=32).map(|i|key(200+i,1)).collect(),
        local_choices:(1..=32).map(|i|key(300+i,1)).collect(),
        shared_choices:(1..=32).map(|i|key(400+i,1)).collect()};
    let selected=key(201,1);
    let op=|context:SharedChoiceContext|Operation{scope:scope(),id:key(999,1),schema:OP_SCHEMA,
        delivery:(1..=32).map(|i|(u(500+i),1)).collect(),
        event:SharedChoiceIntent{context,selected}.event()};
    let valid=op(context.clone());let bytes=encode_operation(&valid).unwrap();
    assert_eq!(bytes.len(),3934);
    assert_eq!(&bytes[..4],b"HLJ1");assert_eq!(bytes[63+32*24],5);
    assert_eq!(decode_operation(scope(),&bytes).unwrap(),valid);
    assert_eq!(decode_mixed(scope(),&bytes).unwrap(),valid.into());
    assert!(decode_operation(scope(),&bytes[..bytes.len()-1]).is_err());
    let mut trailing=bytes;trailing.push(0);assert!(decode_operation(scope(),&trailing).is_err());
    context.shared_choices.insert(key(499,1));
    assert!(encode_operation(&op(context)).is_err());
    let legacy=run(key(10,1));let encoded=encode_operation(&legacy).unwrap();
    assert_eq!(encoded[63],1);assert_eq!(decode_operation(scope(),&encoded).unwrap(),legacy);
}
