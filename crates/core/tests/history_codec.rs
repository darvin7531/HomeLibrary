use homelibrary_core::history::*;
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn id(n:u128,s:u64)->OpId{OpId{origin:u(n),seq:s}}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn op(id:OpId,event:Event)->Operation{Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event}}
fn start()->Operation{op(id(10,1),Event::RunStarted{profile:u(3),run:u(4),kind:RunKind::Initial,
    space:TextSpace{edition:u(5),resource_hash:[7;32],byte_len:100}})}
fn pos()->Operation{op(id(10,2),Event::PositionRecorded{run_start:id(10,1),session:u(6),
    byte_offset:50,kind:PositionKind::Opened,supersedes:None})}
fn traversal()->Operation{op(id(20,1),Event::TraversalRecorded{run_start:id(10,1),session:u(8),
    interval:Interval{start:50,end:90},supersedes:None})}
fn choice()->Operation{op(id(30,1),Event::ResumeChosen{run_start:id(10,1),policy:RESUME_POLICY,
    candidates:BTreeSet::from([id(10,2),id(20,1)]),selected:id(20,1),supersedes_choices:BTreeSet::new()})}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}

#[test]
fn golden_run_started_record_is_fixed(){
    let expected=concat!(
        "484c4a31","0001",
        "00000000000000000000000000000001","00000000000000000000000000000002",
        "0000000000000000000000000000000a","0000000000000001","00","01",
        "00000000000000000000000000000003","00000000000000000000000000000004","00",
        "00000000000000000000000000000005",
        "0707070707070707070707070707070707070707070707070707070707070707",
        "0000000000000064");
    let bytes=encode_operation(&start()).unwrap();
    assert_eq!(hex(&bytes),expected);
    assert_eq!(decode_operation(scope(),&bytes).unwrap(),start());
}

#[test]
fn all_variants_roundtrip_and_replay_without_changes(){
    let ops=vec![start(),pos(),traversal(),choice()];
    let decoded:Vec<_>=ops.iter().map(|op|{
        let bytes=encode_operation(op).unwrap();
        let recovered=decode_operation(scope(),&bytes).unwrap();
        assert_eq!(&recovered,op);
        assert_eq!(encode_operation(&recovered).unwrap(),bytes);
        recovered
    }).collect();
    assert_eq!(replay(scope(),ops).unwrap(),replay(scope(),decoded).unwrap());
}

#[test]
fn optional_reference_enum_and_large_integer_roundtrip(){
    let mut a=pos();a.id.seq=MAX_INTEGER;
    if let Event::PositionRecorded{byte_offset,kind,supersedes,..}=&mut a.event {
        *byte_offset=MAX_INTEGER;*kind=PositionKind::Active;*supersedes=Some(id(10,2));
    }
    a.delivery.insert(u(50),MAX_INTEGER);
    let mut b=start();if let Event::RunStarted{kind,..}=&mut b.event{*kind=RunKind::Reread;}
    for op in [a,b]{assert_eq!(decode_operation(scope(),&encode_operation(&op).unwrap()).unwrap(),op);}
}

#[test]
fn every_truncated_prefix_and_trailing_byte_is_rejected(){
    for op in [start(),pos(),traversal(),choice()]{
        let mut bytes=encode_operation(&op).unwrap();
        for i in 0..bytes.len(){assert!(decode_operation(scope(),&bytes[..i]).is_err(),"prefix {i}");}
        bytes.push(0);
        assert_eq!(decode_operation(scope(),&bytes),Err(CodecError::Trailing));
    }
}

#[test]
fn unsorted_or_duplicate_delivery_entries_rejected(){
    let mut op=start();op.delivery=BTreeMap::from([(u(20),1),(u(30),2)]);
    let bytes=encode_operation(&op).unwrap();
    // Header 62 bytes, count at 62; map entries at 63 and 87.
    let mut swapped=bytes.clone();swapped[63..87].copy_from_slice(&bytes[87..111]);swapped[87..111].copy_from_slice(&bytes[63..87]);
    assert_eq!(decode_operation(scope(),&swapped),Err(CodecError::NonCanonical));
    let mut duplicate=bytes.clone();duplicate[87..111].copy_from_slice(&bytes[63..87]);
    assert_eq!(decode_operation(scope(),&duplicate),Err(CodecError::NonCanonical));
}

#[test]
fn unsorted_or_duplicate_choice_ids_rejected(){
    let bytes=encode_operation(&choice()).unwrap();
    // 63 byte header, tag, run key, policy, count, then two keys.
    let mut swapped=bytes.clone();swapped[91..115].copy_from_slice(&bytes[115..139]);swapped[115..139].copy_from_slice(&bytes[91..115]);
    assert_eq!(decode_operation(scope(),&swapped),Err(CodecError::NonCanonical));
    let mut duplicate=bytes.clone();duplicate[115..139].copy_from_slice(&bytes[91..115]);
    assert_eq!(decode_operation(scope(),&duplicate),Err(CodecError::NonCanonical));
}

#[test]
fn invalid_format_scope_tags_and_limits_fail_closed(){
    let bytes=encode_operation(&start()).unwrap();
    let mut invalid=bytes.clone();invalid[0]=0;
    assert_eq!(decode_operation(scope(),&invalid),Err(CodecError::Format));
    let mut invalid=bytes.clone();invalid[5]=2;
    assert!(matches!(decode_operation(scope(),&invalid),Err(CodecError::Envelope(ReplayError::Unsupported{..}))));
    let mut invalid=bytes.clone();invalid[63]=255;
    assert_eq!(decode_operation(scope(),&invalid),Err(CodecError::NonCanonical));
    let mut invalid=bytes.clone();invalid[62]=33;
    assert_eq!(decode_operation(scope(),&invalid),Err(CodecError::Capacity));
    let other=Scope{library:u(99),epoch:u(2)};
    assert!(matches!(decode_operation(other,&bytes),Err(CodecError::Envelope(ReplayError::ForeignScope(_)))));
    assert_eq!(decode_operation(scope(),&vec![0;MAX_OPERATION_BYTES+1]),Err(CodecError::Capacity));
    let mut invalid=pos();invalid.id.seq=0;
    assert!(encode_operation(&invalid).is_err());
    let mut invalid=start();invalid.scope.library=Uuid::nil();
    assert!(encode_operation(&invalid).is_err());
}

#[test]
fn maximum_reference_sets_fit_and_encode_canonically(){
    let mut c=choice();
    c.delivery=(100..132).map(|i|(u(i),1)).collect();
    if let Event::ResumeChosen{candidates,selected,supersedes_choices,..}=&mut c.event{
        *candidates=(200..264).map(|i|id(i,1)).collect();
        *selected=id(200,1);
        *supersedes_choices=(300..364).map(|i|id(i,1)).collect();
    }
    let bytes=encode_operation(&c).unwrap();
    assert!(bytes.len()<=MAX_OPERATION_BYTES);
    assert_eq!(decode_operation(scope(),&bytes).unwrap(),c);
}

#[test]
fn decoding_does_not_claim_historical_admission(){
    let mut op=traversal();
    if let Event::TraversalRecorded{interval,..}=&mut op.event{interval.end=101;}
    let decoded=decode_operation(scope(),&encode_operation(&op).unwrap()).unwrap();
    let state=replay(scope(),[decoded.clone()]).unwrap();
    assert!(state.pending.contains_key(&op.id));
    let state=replay(scope(),[start(),decoded]).unwrap();
    assert_eq!(state.rejected[&op.id],Rejection::InvalidCoverage);
}
