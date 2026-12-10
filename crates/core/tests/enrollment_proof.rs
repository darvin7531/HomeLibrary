use ed25519_dalek::{Signer, SigningKey};
use homelibrary_core::{history::Scope, replication::*};
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
fn key(n: u8) -> SigningKey { SigningKey::from_bytes(&[n; 32]) }
fn context() -> EnrollmentContext {
    EnrollmentContext {
        scope: Scope { library: u(1), epoch: u(2) },
        authority: AuthorityId(u(3)), device: DeviceId(u(4)), origin: u(5),
        device_key: key(7).verifying_key().to_bytes(),
        challenge: [8; 32], transcript_hash: [9; 32],
    }
}
fn anchor(c: &EnrollmentContext, n: u8) -> EnrollmentAnchor {
    EnrollmentAnchor::new(c.scope, c.authority, key(n).verifying_key().to_bytes()).unwrap()
}
fn evidence(a: &EnrollmentAnchor, c: EnrollmentContext) -> EnrollmentEvidence {
    EnrollmentEvidence {
        context: c,
        device_signature: key(7).sign(&enrollment_signing_message(a, &c, EnrollmentSigner::Device).unwrap()).to_bytes(),
        authority_signature: key(6).sign(&enrollment_signing_message(a, &c, EnrollmentSigner::Authority).unwrap()).to_bytes(),
    }
}

#[test]
fn both_roles_bind_exact_context_and_independent_anchor() {
    let c = context();
    let a = anchor(&c, 6);
    let e = evidence(&a, c);
    assert_eq!(check_enrollment(&a, &c, &e).unwrap().context(), &c);
    assert_eq!(check_enrollment(&a, &c, &e), check_enrollment(&a, &c, &e));
    assert_eq!(check_enrollment(&anchor(&c, 10), &c, &e), Err(EnrollmentError::DeviceSignature));
    let mut altered = e;
    altered.device_signature[0] ^= 1;
    assert_eq!(check_enrollment(&a, &c, &altered), Err(EnrollmentError::DeviceSignature));
    altered = e;
    altered.authority_signature[0] ^= 1;
    assert_eq!(check_enrollment(&a, &c, &altered), Err(EnrollmentError::AuthoritySignature));
}

#[test]
fn replay_in_different_confirmation_or_binding_is_rejected() {
    let c = context();
    let a = anchor(&c, 6);
    let e = evidence(&a, c);
    for changed in [
        EnrollmentContext { challenge: [10; 32], ..c },
        EnrollmentContext { transcript_hash: [11; 32], ..c },
        EnrollmentContext { device: DeviceId(u(44)), ..c },
        EnrollmentContext { origin: u(55), ..c },
        EnrollmentContext { device_key: key(12).verifying_key().to_bytes(), ..c },
    ] {
        assert_eq!(check_enrollment(&a, &changed, &e), Err(EnrollmentError::Mismatch));
        let altered = EnrollmentEvidence { context: changed, ..e };
        assert_eq!(check_enrollment(&a, &changed, &altered), Err(EnrollmentError::DeviceSignature));
    }
    for changed in [
        EnrollmentContext { scope: Scope { library: u(99), ..c.scope }, ..c },
        EnrollmentContext { scope: Scope { epoch: u(99), ..c.scope }, ..c },
        EnrollmentContext { authority: AuthorityId(u(99)), ..c },
    ] {
        assert_eq!(check_enrollment(&a, &changed, &e), Err(EnrollmentError::Mismatch));
        assert_eq!(check_enrollment(&a, &changed, &EnrollmentEvidence { context: changed, ..e }), Err(EnrollmentError::Context));
    }
}

#[test]
fn role_domains_and_invalid_contexts_fail_closed() {
    let c = context();
    let a = anchor(&c, 6);
    let e = evidence(&a, c);
    let mut expected = b"HomeLibrary/enrollment-device/v1\0".to_vec();
    for id in [c.scope.library, c.scope.epoch, c.authority.0, c.device.0, c.origin] {
        expected.extend_from_slice(id.as_bytes());
    }
    expected.extend_from_slice(key(6).verifying_key().as_bytes());
    expected.extend_from_slice(&c.device_key);
    expected.extend_from_slice(&c.challenge);
    expected.extend_from_slice(&c.transcript_hash);
    assert_eq!(enrollment_signing_message(&a, &c, EnrollmentSigner::Device).unwrap(), expected);
    let wrong = key(6).sign(&expected).to_bytes();
    assert_eq!(check_enrollment(&a, &c, &EnrollmentEvidence { authority_signature: wrong, ..e }), Err(EnrollmentError::AuthoritySignature));
    for invalid in [
        EnrollmentContext { challenge: [0; 32], ..c },
        EnrollmentContext { transcript_hash: [0; 32], ..c },
        EnrollmentContext { origin: Uuid::nil(), ..c },
        EnrollmentContext { device: DeviceId(Uuid::nil()), ..c },
    ] {
        assert_eq!(enrollment_signing_message(&a, &invalid, EnrollmentSigner::Device), Err(EnrollmentError::Context));
    }
    for invalid in [
        EnrollmentContext { device_key: key(6).verifying_key().to_bytes(), ..c },
        EnrollmentContext { device_key: [0; 32], ..c },
    ] {
        assert_eq!(enrollment_signing_message(&a, &invalid, EnrollmentSigner::Device), Err(EnrollmentError::Key));
    }
    assert!(matches!(EnrollmentAnchor::new(c.scope, c.authority, [0; 32]), Err(EnrollmentError::Key)));
}
