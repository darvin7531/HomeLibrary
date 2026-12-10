use ed25519_dalek::{Signer, SigningKey};
use homelibrary_core::{Runtime, RuntimeConfig, Library, replication::*};
use uuid::Uuid;

#[test]
fn runtime_local_enrollment_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(dir.path(), RuntimeConfig::default()).unwrap();
    let h = runtime.handle();
    let scope = h.init_history().unwrap().wait().unwrap();
    let authority = AuthorityId(Uuid::from_u128(10));
    let owner = SigningKey::from_bytes(&[6; 32]);
    let device = SigningKey::from_bytes(&[7; 32]);
    let anchor = EnrollmentAnchor::new(scope, authority, owner.verifying_key().to_bytes()).unwrap();
    let context = EnrollmentContext { scope, authority, device: DeviceId(Uuid::from_u128(11)),
        origin: Uuid::from_u128(12), device_key: device.verifying_key().to_bytes(),
        challenge: [13; 32], transcript_hash: [14; 32] };
    let evidence = EnrollmentEvidence { context,
        device_signature: device.sign(&enrollment_signing_message(&anchor, &context, EnrollmentSigner::Device).unwrap()).to_bytes(),
        authority_signature: owner.sign(&enrollment_signing_message(&anchor, &context, EnrollmentSigner::Authority).unwrap()).to_bytes() };
    assert!(h.enrollment_members(anchor.clone()).unwrap().wait().is_err());
    h.initialize_enrollment(anchor.clone()).unwrap().wait().unwrap();
    assert!(h.initialize_enrollment(anchor.clone()).unwrap().wait().is_err());
    h.begin_enrollment(anchor.clone(), context, 300).unwrap().wait().unwrap();
    assert!(h.enrollment_members(anchor.clone()).unwrap().wait().unwrap().is_empty());
    assert_eq!(h.commit_enrollment(anchor.clone(), context, evidence).unwrap().wait().unwrap(), EnrollmentReceipt::Committed);
    runtime.shutdown().unwrap();
    let mut lib = Library::open(dir.path()).unwrap();
    let members = lib.enrollment_members(anchor.clone()).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].context, context);
    assert_eq!(members[0].device_signature, evidence.device_signature);
    assert_eq!(lib.commit_enrollment(anchor.clone(), context, evidence).unwrap(), EnrollmentReceipt::ExactRetry);
    let wrong = EnrollmentAnchor::new(scope, authority, device.verifying_key().to_bytes()).unwrap();
    assert!(lib.enrollment_members(wrong).is_err());
    let foreign = EnrollmentAnchor::new(homelibrary_core::history::Scope { epoch: Uuid::from_u128(999), ..scope },
        authority, owner.verifying_key().to_bytes()).unwrap();
    assert!(lib.enrollment_members(foreign).is_err());
    drop(lib);
    std::fs::remove_file(dir.path().join("enrollment.db")).unwrap();
    let mut lib = Library::open(dir.path()).unwrap();
    assert!(lib.enrollment_members(anchor.clone()).is_err());
    assert!(lib.initialize_enrollment(anchor).is_err());
}
