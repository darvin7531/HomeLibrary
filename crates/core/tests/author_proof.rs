use ed25519_dalek::{Signer,SigningKey};
use homelibrary_core::{history::*,replication::*};
use std::collections::BTreeMap;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn device(n:u128)->DeviceId{DeviceId(u(n))}
fn roster()->EpochRosterDraft{
    EpochRosterDraft{scope:Scope{library:u(1),epoch:u(2)},authority:AuthorityId(u(3)),
        origins:BTreeMap::from([(device(10),u(100)),(device(11),u(101)),(device(12),u(102))])}
}
// Deterministic test fixtures only; never use these keys outside tests.
fn key(n:u8)->SigningKey{SigningKey::from_bytes(&[n;32])}
fn keys()->BTreeMap<DeviceId,[u8;32]>{
    BTreeMap::from([(device(10),key(10).verifying_key().to_bytes()),
        (device(11),key(11).verifying_key().to_bytes()),(device(12),key(12).verifying_key().to_bytes())])
}
fn run(scope:Scope,origin:u128,seq:u64,len:u64)->Vec<u8>{
    encode_operation(&Operation{scope,id:OpId{origin:u(origin),seq},schema:OP_SCHEMA,
        delivery:BTreeMap::new(),event:Event::RunStarted{profile:u(9),run:u(1000+origin+seq as u128),
            kind:RunKind::Initial,space:TextSpace{edition:u(8),resource_hash:[7;32],byte_len:len}}}).unwrap()
}
fn sign<'a>(r:&EpochRosterDraft,author:DeviceId,signer:&SigningKey,record:&'a [u8])->AuthorProof<'a>{
    let message=author_signing_message(r,author,record).unwrap();
    AuthorProof{author,record,signature:signer.sign(&message).to_bytes()}
}
#[test]
fn detached_author_proof_is_relay_independent_and_binds_exact_original_bytes(){
    let r=roster();let set=AuthorKeysetDraft::new(r.clone(),keys()).unwrap();
    let a=run(r.scope,100,1,100);let b=run(r.scope,101,1,100);
    let pa=sign(&r,device(10),&key(10),&a);let pb=sign(&r,device(11),&key(11),&b);
    let checked=set.check(pa).unwrap();
    assert_eq!(checked.author,device(10));
    assert_eq!(checked.id,ScopedOperationId{scope:r.scope,operation:OpId{origin:u(100),seq:1}});
    assert_eq!(set.check_batch(&[pb,pa]).unwrap()[1],checked);
    // A relay cannot replace the author or sign the same origin with its key.
    assert_eq!(set.check(AuthorProof{author:device(11),..pa}),Err(AuthorProofError::Origin));
    assert_eq!(set.check(sign(&r,device(10),&key(11),&a)),Err(AuthorProofError::Signature));
    let changed=run(r.scope,100,1,101);
    assert_eq!(set.check(AuthorProof{record:&changed,..pa}),Err(AuthorProofError::Signature));
    let mut invalid=pa;invalid.signature[0]^=1;
    assert_eq!(set.check(invalid),Err(AuthorProofError::Signature));
    assert_eq!(set.check_batch(&[pb,invalid]),Err(AuthorProofError::Signature));
    assert_eq!(set.check_batch(&[pa,pa]),Err(AuthorProofError::Duplicate));
    let equivocation=sign(&r,device(10),&key(10),&changed);
    assert_eq!(set.check_batch(&[pa,equivocation]),Err(AuthorProofError::Duplicate));
    // Individual validity doesn't imply durable equivocation detection.
    assert!(set.check(equivocation).is_ok());
}
#[test]
fn proof_cannot_cross_scope_or_survive_removed_binding(){
    let r=roster();let a=run(r.scope,100,1,100);let proof=sign(&r,device(10),&key(10),&a);
    let mut next=r.clone();next.scope.epoch=u(4);
    let new_set=AuthorKeysetDraft::new(next.clone(),keys()).unwrap();
    assert_eq!(new_set.check(proof),Err(AuthorProofError::Record));
    let rewritten=run(next.scope,100,1,100);
    assert_eq!(new_set.check(AuthorProof{record:&rewritten,..proof}),Err(AuthorProofError::Signature));
    next.scope=r.scope;next.scope.library=u(99);
    assert_eq!(AuthorKeysetDraft::new(next,keys()).unwrap().check(proof),Err(AuthorProofError::Record));
    let mut reduced=r;reduced.origins.remove(&device(10));
    let mut reduced_keys=keys();reduced_keys.remove(&device(10));
    assert_eq!(AuthorKeysetDraft::new(reduced,reduced_keys).unwrap().check(proof),Err(AuthorProofError::Origin));
}
#[test]
fn key_roster_refuses_weak_noncanonical_duplicate_and_missing_keys(){
    let r=roster();
    let mut k=keys();k.remove(&device(10));
    assert!(matches!(AuthorKeysetDraft::new(r.clone(),k),Err(AuthorProofError::Roster)));
    let mut k=keys();k.insert(device(11),key(10).verifying_key().to_bytes());
    assert!(matches!(AuthorKeysetDraft::new(r.clone(),k),Err(AuthorProofError::Roster)));
    // Encoded Edwards identity (small-order public key).
    let mut identity=[0u8;32];identity[0]=1;
    let mut k=keys();k.insert(device(10),identity);
    assert!(matches!(AuthorKeysetDraft::new(r.clone(),k),Err(AuthorProofError::Key)));
    // Noncanonical encoding of y=1: p+1 = 2^255-18.
    let mut noncanonical=[0xff;32];noncanonical[0]=0xee;noncanonical[31]=0x7f;
    let mut k=keys();k.insert(device(10),noncanonical);
    assert!(matches!(AuthorKeysetDraft::new(r.clone(),k),Err(AuthorProofError::Key)));
    let mut k=keys();k.insert(device(10),[0xff;32]);
    assert!(matches!(AuthorKeysetDraft::new(r,k),Err(AuthorProofError::Key)));
}
#[test]
fn message_has_explicit_domain_scope_author_and_length_and_batches_are_bounded(){
    let r=roster();let a=run(r.scope,100,1,100);
    let message=author_signing_message(&r,device(10),&a).unwrap();
    let mut expected=b"HomeLibrary/operation-author/v1\0".to_vec();
    expected.extend_from_slice(u(1).as_bytes());expected.extend_from_slice(u(2).as_bytes());
    expected.extend_from_slice(u(10).as_bytes());expected.extend_from_slice(&(a.len() as u32).to_be_bytes());
    expected.extend_from_slice(&a);assert_eq!(message,expected);
    let set=AuthorKeysetDraft::new(r.clone(),keys()).unwrap();
    let proof=sign(&r,device(10),&key(10),&a);
    assert_eq!(set.check_batch(&[]),Err(AuthorProofError::Capacity));
    assert_eq!(set.check_batch(&[proof;MAX_JOURNAL_BATCH+1]),Err(AuthorProofError::Capacity));
    let mut invalid=a.clone();invalid[0]^=1;
    assert_eq!(set.check(AuthorProof{record:&invalid,..proof}),Err(AuthorProofError::Record));
    let oversized=vec![0;homelibrary_core::mixed_journal::MAX_MIXED_RECORD_BYTES+1];
    assert_eq!(set.check(AuthorProof{record:&oversized,..proof}),Err(AuthorProofError::Capacity));
    // Signature over raw bytes without the application domain is not a proof.
    assert_eq!(set.check(AuthorProof{signature:key(10).sign(&a).to_bytes(),..proof}),Err(AuthorProofError::Signature));
}
