use ed25519_dalek::{Signer,SigningKey};
use homelibrary_core::{Library, history::*, catalog::*, replication::*};
use std::collections::BTreeMap;
use uuid::Uuid;
fn u(n:u128)->Uuid {Uuid::from_u128(n)}
fn approve(anchor:&EnrollmentAnchor,owner:&SigningKey,key:&SigningKey,origin:Uuid,n:u8)->EnrollmentEvidence {
    let c=EnrollmentContext{scope:anchor.scope(),authority:anchor.authority(),device:DeviceId(u(n as u128)),origin,
        device_key:key.verifying_key().to_bytes(),challenge:[n;32],transcript_hash:[n+1;32]};
    EnrollmentEvidence{context:c,
        device_signature:key.sign(&enrollment_signing_message(anchor,&c,EnrollmentSigner::Device).unwrap()).to_bytes(),
        authority_signature:owner.sign(&enrollment_signing_message(anchor,&c,EnrollmentSigner::Authority).unwrap()).to_bytes()}
}
#[test]
fn two_local_devices_join_and_exchange_catalog_and_history() {
    let a=tempfile::tempdir().unwrap();let b=tempfile::tempdir().unwrap();
    let mut host=Library::open(a.path()).unwrap();let mut guest=Library::open(b.path()).unwrap();
    let scope=host.init_history().unwrap();
    let profile=Uuid::parse_str(&host.identity().unwrap().profile_id).unwrap();
    let host_origin=Uuid::parse_str(&host.identity().unwrap().origin_id).unwrap();
    let guest_origin=Uuid::parse_str(&guest.identity().unwrap().origin_id).unwrap();
    let owner=SigningKey::from_bytes(&[6;32]);let ka=SigningKey::from_bytes(&[7;32]);let kb=SigningKey::from_bytes(&[8;32]);
    let anchor=EnrollmentAnchor::new(scope,AuthorityId(u(10)),owner.verifying_key().to_bytes()).unwrap();
    let ea=approve(&anchor,&owner,&ka,host_origin,11);let eb=approve(&anchor,&owner,&kb,guest_origin,13);
    host.initialize_enrollment(anchor.clone()).unwrap();
    for e in [ea,eb] {
        host.begin_enrollment(anchor.clone(),e.context,300).unwrap();
        host.commit_enrollment(anchor.clone(),e.context,e).unwrap();
    }
    let plan=SharedLibraryJoin{profile,local:eb.context,members:host.enrollment_members(anchor.clone()).unwrap()};
    let wrong=SharedLibraryJoin{local:ea.context,..plan.clone()};
    assert!(guest.join_shared_library(anchor.clone(),&wrong).is_err());
    guest.join_shared_library(anchor.clone(),&plan).unwrap();
    guest.join_shared_library(anchor.clone(),&plan).unwrap();
    assert_eq!(guest.identity().unwrap().origin_id,guest_origin.to_string());
    assert_eq!(guest.identity().unwrap().library_id,scope.library.to_string());
    assert_eq!(guest.identity().unwrap().profile_id,profile.to_string());

    let create=LocalCatalogCommand::Create{entity:EntityId{kind:EntityKind::Work,id:u(20)},parent:None,
        fields:BTreeMap::from([(Field::Title,Value::Text("Shared book".into()))])};
    assert!(host.append_signed_catalog(anchor.clone(),ea.context.device,&kb,u(21),&create).is_err());
    let catalog=host.append_signed_catalog(anchor.clone(),ea.context.device,&ka,u(21),&create).unwrap();
    assert_eq!(host.append_signed_catalog(anchor.clone(),ea.context.device,&ka,u(21),&create).unwrap(),catalog);
    let page=host.signed_operation_page(anchor.clone(),host_origin,0,64).unwrap();
    assert_eq!(page,vec![catalog]);
    assert_eq!(guest.receive_signed_operations(anchor.clone(),&page).unwrap().inserted,1);
    let reading=LocalHistoryCommand::Record(Event::RunStarted{profile,run:u(23),kind:RunKind::Initial,
        space:TextSpace{edition:u(24),resource_hash:[9;32],byte_len:100}});
    let history=guest.append_signed_history(anchor.clone(),eb.context.device,&kb,u(25),&reading).unwrap();
    assert_eq!(guest.append_signed_history(anchor.clone(),eb.context.device,&kb,u(25),&reading).unwrap(),history);
    let page=guest.signed_operation_page(anchor.clone(),guest_origin,0,64).unwrap();
    assert_eq!(page,vec![history]);
    assert_eq!(host.receive_signed_operations(anchor.clone(),&page).unwrap().inserted,1);
    assert_eq!(host.mixed_records(scope).unwrap(),guest.mixed_records(scope).unwrap());
    assert!(guest.mixed_replay(scope).unwrap().is_complete());
    drop(guest);
    let mut guest=Library::open(b.path()).unwrap();
    let old=LocalHistoryCommand::Record(Event::RunStarted{profile,run:u(26),kind:RunKind::Initial,
        space:TextSpace{edition:u(27),resource_hash:[9;32],byte_len:100}});
    guest.history_append(scope,u(28),&old).unwrap();
    assert!(guest.append_signed_history(anchor.clone(),eb.context.device,&kb,u(28),&old).is_err());
    assert!(guest.signed_operation_page(anchor,guest_origin,1,64).unwrap().is_empty());
}
