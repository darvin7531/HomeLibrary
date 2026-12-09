use homelibrary_core::{catalog::*, history::*, mixed_journal::*};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn id(origin: u128, seq: u64) -> OpId { OpId { origin: u(origin), seq } }
fn scope() -> Scope { Scope { library: u(1), epoch: u(2) } }
fn work(n: u128) -> EntityId { EntityId { kind: EntityKind::Work, id: u(n) } }
fn edition(n: u128) -> EntityId { EntityId { kind: EntityKind::Edition, id: u(n) } }
fn text(s: &str) -> Value { Value::Text(s.into()) }
fn fields() -> Fields { BTreeMap::from([(Field::Title, text("Ностос 📚")), (Field::CoverHash, Value::CoverHash([42;32]))]) }
fn refs(ids: &[OpId]) -> BTreeSet<OpId> { ids.iter().copied().collect() }
fn cat(key: OpId, event: CatalogEvent) -> MixedOperation {
    MixedOperation::Catalog(CatalogEnvelope { schema: CATALOG_ENVELOPE_SCHEMA,
        fact: CatalogFact { scope: scope(), id: key, event }, delivery: BTreeMap::new() })
}
fn create(key: OpId, fields: Fields) -> MixedOperation {
    cat(key, CatalogEvent::Create { entity: work(50), parent: None, fields })
}
fn history(key: OpId, event: Event) -> Operation {
    Operation { scope: scope(), id: key, schema: OP_SCHEMA, delivery: BTreeMap::new(), event }
}
fn run(key: OpId) -> Operation {
    history(key, Event::RunStarted { profile:u(100), run:u(101), kind:RunKind::Initial,
        space:TextSpace {edition:u(102), resource_hash:[9;32], byte_len:100} })
}
fn roundtrip(op: &MixedOperation) -> Vec<u8> {
    let bytes = encode_mixed(op).unwrap();
    let decoded = decode_mixed(scope(), &bytes).unwrap();
    assert_eq!(&decoded, op);
    assert_eq!(encode_mixed(&decoded).unwrap(), bytes);
    bytes
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("") }

#[test]
fn legacy_hlj1_delegated_byte_for_byte_for_every_event() {
    let a=id(10,1); let b=id(10,2); let c=id(10,3); let d=id(10,4);
    let events = [
        run(a),
        history(b, Event::PositionRecorded{run_start:a,session:u(103),byte_offset:20,kind:PositionKind::Active,supersedes:None}),
        history(c, Event::TraversalRecorded{run_start:a,session:u(103),interval:Interval{start:20,end:40},supersedes:Some(b)}),
        history(d, Event::ResumeChosen{run_start:a,policy:RESUME_POLICY,candidates:refs(&[c]),selected:c,supersedes_choices:BTreeSet::new()}),
    ];
    for op in events {
        let old=encode_operation(&op).unwrap();
        assert_eq!(&old[..4],b"HLJ1");
        assert_eq!(roundtrip(&MixedOperation::History(op)),old);
    }
    // HLC1 must not be interpreted by the legacy-only decoder.
    let bytes=roundtrip(&create(a,fields()));
    assert_eq!(decode_operation(scope(),&bytes),Err(CodecError::Format));
}

#[test]
fn golden_catalog_delete_layout() {
    let op=cat(id(10,2),CatalogEvent::Delete{entity:work(50),generation:id(10,1)});
    let bytes=roundtrip(&op);
    assert_eq!(hex(&bytes),concat!(
        "484c4331","0001",
        "00000000000000000000000000000001","00000000000000000000000000000002",
        "0000000000000000000000000000000a","0000000000000002","00",
        "03","01","00000000000000000000000000000032",
        "0000000000000000000000000000000a","0000000000000001"));
}

#[test]
fn every_catalog_event_and_explicit_clear_roundtrips() {
    let a=id(10,1); let b=id(10,2); let c=id(10,3); let d=id(10,4); let e=id(20,1);
    let ops=[
        create(a,fields()),
        cat(b,CatalogEvent::Create{entity:edition(51),parent:Some(a),fields:fields()}),
        cat(c,CatalogEvent::Patch{entity:work(50),generation:a,fields:BTreeMap::from([
            (Field::Title,FieldPatch{value:None,observed:refs(&[a,e])}),
            (Field::Description,FieldPatch{value:Some(text("новое")),observed:BTreeSet::new()})])}),
        cat(d,CatalogEvent::NewGeneration{entity:work(50),parents:refs(&[a]),acknowledged_deletes:refs(&[c]),source:a,fields:fields()}),
        cat(e,CatalogEvent::Delete{entity:work(50),generation:a}),
    ];
    for mut op in ops {
        if let MixedOperation::Catalog(c)=&mut op { c.delivery.insert(u(30),2); }
        let bytes=roundtrip(&op);
        assert_eq!(&bytes[..4],b"HLC1");
        for i in 0..bytes.len() { assert!(decode_mixed(scope(),&bytes[..i]).is_err(),"prefix {i}"); }
        let mut extra=bytes;extra.push(0);
        assert_eq!(decode_mixed(scope(),&extra),Err(MixedCodecError::Trailing));
    }
}

#[test]
fn malformed_tags_scope_schema_and_utf8_rejected() {
    let bytes=roundtrip(&create(id(10,1),BTreeMap::from([(Field::Title,text("x"))])));
    // Header: 4 magic, 2 schema, 32 scope, 24 ID, 1 delivery count;
    // event, entity kind/UUID, optional parent, field count, field, value, u16 length, text.
    for offset in [0,63,64,81,83,84] {
        let mut bad=bytes.clone();bad[offset]=255;
        assert!(decode_mixed(scope(),&bad).is_err(),"offset {offset}");
    }
    let mut bad=bytes.clone();bad[5]=2;
    assert!(matches!(decode_mixed(scope(),&bad),Err(MixedCodecError::Envelope(MixedError::UnsupportedCatalog(..)))));
    let mut bad=bytes.clone();*bad.last_mut().unwrap()=255;
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::Utf8));
    let mut bad=bytes.clone();bad[85]=255;
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::Capacity));
    let foreign=Scope{epoch:u(99),..scope()};
    assert!(matches!(decode_mixed(foreign,&bytes),Err(MixedCodecError::Envelope(MixedError::Catalog(CatalogError::ForeignScope(_))))));
    let mut op=create(id(10,1),fields());
    if let MixedOperation::Catalog(c)=&mut op { c.fact.scope.library=Uuid::nil(); }
    assert_eq!(encode_mixed(&op),Err(MixedCodecError::Envelope(MixedError::InvalidScope)));
}

#[test]
fn ordered_unique_field_maps_and_reference_sets_enforced() {
    let op=create(id(10,1),BTreeMap::from([(Field::Title,text("a")),(Field::Author,text("b"))]));
    let bytes=roundtrip(&op);
    // Each encoded text field is 5 bytes: field/value/length/text.
    for first in [1,2] {
        let mut bad=bytes.clone();bad[83]=first;bad[88]=1;
        assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::NonCanonical));
    }
    let a=id(20,1); let b=id(21,1);
    let op=cat(id(10,2),CatalogEvent::Patch{entity:work(50),generation:id(10,1),
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:None,observed:refs(&[a,b])})])});
    let bytes=roundtrip(&op);
    // Last 48 bytes are two 24-byte keys.
    let start=bytes.len()-48;
    let mut bad=bytes.clone();bad[start+24..].copy_from_slice(&bytes[start..start+24]);
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::NonCanonical));
    let mut bad=bytes.clone();bad[start..start+24].copy_from_slice(&bytes[start+24..]);
    bad[start+24..].copy_from_slice(&bytes[start..start+24]);
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::NonCanonical));
    let mut bad=bytes;bad[start-1]=65;
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::Capacity));
}

#[test]
fn delivery_order_and_invalid_semantic_envelope_fail() {
    let mut op=create(id(10,1),fields());
    if let MixedOperation::Catalog(c)=&mut op { c.delivery.extend([(u(20),1),(u(21),2)]); }
    let bytes=roundtrip(&op);
    let mut bad=bytes.clone();bad[87..111].copy_from_slice(&bytes[63..87]);
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::NonCanonical));
    let mut bad=bytes.clone();bad[63..87].copy_from_slice(&bytes[87..111]);bad[87..111].copy_from_slice(&bytes[63..87]);
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::NonCanonical));
    let mut bad=bytes;bad[62]=33;
    assert_eq!(decode_mixed(scope(),&bad),Err(MixedCodecError::Capacity));
    if let MixedOperation::Catalog(c)=&mut op { c.delivery.insert(u(10),1); }
    assert!(matches!(encode_mixed(&op),Err(MixedCodecError::Envelope(MixedError::InvalidCatalog(..)))));
}

#[test]
fn largest_typed_catalog_patch_fits_record_budget_without_raising_legacy_limit() {
    let ids=(100..164).map(|n|id(n,1)).collect::<BTreeSet<_>>();
    let mut patches=BTreeMap::new();
    for field in [Field::Title,Field::Author,Field::Series,Field::Volume,Field::Description] {
        patches.insert(field,FieldPatch{value:Some(text(&"x".repeat(MAX_METADATA_TEXT_BYTES))),observed:ids.clone()});
    }
    patches.insert(Field::CoverHash,FieldPatch{value:Some(Value::CoverHash([0;32])),observed:ids});
    let mut op=cat(id(10,2),CatalogEvent::Patch{entity:work(50),generation:id(10,1),fields:patches});
    if let MixedOperation::Catalog(c)=&mut op { c.delivery.extend((200..232).map(|n|(u(n),1))); }
    let bytes=roundtrip(&op);
    assert!(bytes.len()>MAX_OPERATION_BYTES && bytes.len()<=MAX_CATALOG_RECORD_BYTES);
    assert_eq!(decode_mixed(scope(),&vec![0;MAX_MIXED_RECORD_BYTES+1]),Err(MixedCodecError::Capacity));
    let mut oversized=vec![0;MAX_OPERATION_BYTES+1];oversized[..4].copy_from_slice(b"HLJ1");
    assert_eq!(decode_mixed(scope(),&oversized),Err(MixedCodecError::History(CodecError::Capacity)));
    assert!(encode_mixed(&create(id(10,1),BTreeMap::from([(Field::Title,text(&"x".repeat(MAX_METADATA_TEXT_BYTES+1)))]))).is_err());
}

#[test]
fn decoded_mixed_stream_preserves_semantics_and_missing_dependencies() {
    let a=id(10,1);let b=id(10,2);let c=id(10,3);
    let ops=vec![create(a,fields()),run(b).into(),
        history(c,Event::PositionRecorded{run_start:b,session:u(103),byte_offset:40,kind:PositionKind::Active,supersedes:None}).into()];
    let decoded=ops.iter().rev().map(|op|decode_mixed(scope(),&encode_mixed(op).unwrap()).unwrap()).collect::<Vec<_>>();
    let expected=replay_mixed(scope(),ops).unwrap();
    assert_eq!(replay_mixed(scope(),decoded.clone()).unwrap(),expected);
    let partial=replay_mixed(scope(),decoded.into_iter().filter(|op|op.id()!=a)).unwrap();
    assert!(partial.accepted().is_empty() && partial.catalog().is_none());
}
