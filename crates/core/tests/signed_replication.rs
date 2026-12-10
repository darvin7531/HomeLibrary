use ed25519_dalek::{Signer, SigningKey};
use homelibrary_core::{Library, history::*, replication::*};
use std::collections::BTreeMap;
use uuid::Uuid;
fn u(n:u128)->Uuid {Uuid::from_u128(n)}
fn operation(scope:Scope,origin:Uuid,seq:u64,len:u64)->Vec<u8> {
    encode_operation(&Operation { scope, id:OpId{origin,seq}, schema:OP_SCHEMA,
        delivery:BTreeMap::new(), event:Event::RunStarted{profile:u(9),run:u(1000+seq as u128),
            kind:RunKind::Initial,space:TextSpace{edition:u(8),resource_hash:[7;32],byte_len:len}} }).unwrap()
}
#[test]
fn signed_receive_and_relay_preserve_evidence_and_refuse_substitution() {
    let dir=tempfile::tempdir().unwrap();
    let mut lib=Library::open(dir.path()).unwrap();
    let scope=lib.init_history().unwrap();
    let owner=SigningKey::from_bytes(&[6;32]);let device=SigningKey::from_bytes(&[7;32]);
    let authority=AuthorityId(u(10));
    let anchor=EnrollmentAnchor::new(scope,authority,owner.verifying_key().to_bytes()).unwrap();
    let context=EnrollmentContext{scope,authority,device:DeviceId(u(11)),origin:u(12),
        device_key:device.verifying_key().to_bytes(),challenge:[13;32],transcript_hash:[14;32]};
    let e=EnrollmentEvidence{context,
        device_signature:device.sign(&enrollment_signing_message(&anchor,&context,EnrollmentSigner::Device).unwrap()).to_bytes(),
        authority_signature:owner.sign(&enrollment_signing_message(&anchor,&context,EnrollmentSigner::Authority).unwrap()).to_bytes()};
    lib.initialize_enrollment(anchor.clone()).unwrap();
    lib.begin_enrollment(anchor.clone(),context,300).unwrap();
    assert!(lib.replication_roster(anchor.clone()).is_err());
    lib.commit_enrollment(anchor.clone(),context,e).unwrap();
    let roster=lib.replication_roster(anchor.clone()).unwrap();
    let sign=|record:Vec<u8>| SignedOperation{author:context.device,
        signature:device.sign(&author_signing_message(&roster,context.device,&record).unwrap()).to_bytes(),record};
    let op=sign(operation(scope,context.origin,1,100));
    let mut bad=op.clone();bad.signature[0]^=1;
    assert!(lib.receive_signed_operations(anchor.clone(),&[bad]).is_err());
    assert!(lib.mixed_records(scope).unwrap().is_empty());
    assert_eq!(lib.receive_signed_operations(anchor.clone(),std::slice::from_ref(&op)).unwrap().inserted,1);
    let conflicting=sign(operation(scope,context.origin,1,101));
    assert!(lib.receive_signed_operations(anchor.clone(),&[conflicting]).is_err());
    // Old unsigned E1 evidence never appears in the signed relay page.
    lib.mixed_store(scope,&[operation(scope,context.origin,2,100)]).unwrap();
    drop(lib);
    let mut lib=Library::open(dir.path()).unwrap();
    assert_eq!(lib.receive_signed_operations(anchor.clone(),std::slice::from_ref(&op)).unwrap().duplicates,1);
    assert_eq!(lib.signed_operation_page(anchor.clone(),context.origin,0,64).unwrap(),vec![op]);
    assert!(lib.signed_operation_page(anchor,context.origin,1,64).unwrap().is_empty());
}
