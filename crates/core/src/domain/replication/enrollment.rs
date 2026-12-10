//! Offline enrollment proof experiment. No network admission or durable trust.
use super::{author::checked_key, AuthorityId, DeviceId};
use crate::history::Scope;
use ed25519_dalek::{Signature, VerifyingKey};
use thiserror::Error;
use uuid::Uuid;

const DEVICE_DOMAIN: &[u8] = b"HomeLibrary/enrollment-device/v1\0";
const OWNER_DOMAIN: &[u8] = b"HomeLibrary/enrollment-authority/v1\0";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EnrollmentError {
    #[error("invalid trust anchor or enrollment context")]
    Context,
    #[error("invalid or reused enrollment public key")]
    Key,
    #[error("evidence does not match the locally expected confirmation")]
    Mismatch,
    #[error("invalid device proof of possession")]
    DeviceSignature,
    #[error("invalid authority approval")]
    AuthoritySignature,
}

/// The caller must obtain this independently from an authenticated local
/// trust decision. Constructing it does not authenticate a remote authority.
#[derive(Debug, Clone)]
pub struct EnrollmentAnchor {
    scope: Scope,
    authority: AuthorityId,
    key: VerifyingKey,
}

impl EnrollmentAnchor {
    pub fn scope(&self) -> Scope { self.scope }
    pub fn authority(&self) -> AuthorityId { self.authority }

    pub(super) fn pin_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(80);
        bytes.extend_from_slice(self.scope.library.as_bytes());
        bytes.extend_from_slice(self.scope.epoch.as_bytes());
        bytes.extend_from_slice(self.authority.0.as_bytes());
        bytes.extend_from_slice(self.key.as_bytes());
        bytes
    }

    pub fn new(scope: Scope, authority: AuthorityId, key: [u8; 32]) -> Result<Self, EnrollmentError> {
        if scope.library.is_nil() || scope.epoch.is_nil() || authority.0.is_nil() {
            return Err(EnrollmentError::Context);
        }
        let key = checked_key(&key).map_err(|_| EnrollmentError::Key)?;
        Ok(Self { scope, authority, key })
    }
}

/// Fixed-size candidate confirmation context. The caller supplies the
/// locally expected context from a future authenticated pairing session,
/// including a fresh challenge and the hash of its reviewed transcript.
/// No challenge generation, expiry, consumption or transport here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnrollmentContext {
    pub scope: Scope,
    pub authority: AuthorityId,
    pub device: DeviceId,
    pub origin: Uuid,
    pub device_key: [u8; 32],
    pub challenge: [u8; 32],
    pub transcript_hash: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrollmentSigner {
    Device,
    Authority,
}

fn validate(anchor: &EnrollmentAnchor, context: &EnrollmentContext) -> Result<VerifyingKey, EnrollmentError> {
    if context.scope != anchor.scope || context.authority != anchor.authority
        || context.device.0.is_nil() || context.origin.is_nil()
        || context.challenge == [0; 32] || context.transcript_hash == [0; 32]
    {
        return Err(EnrollmentError::Context);
    }
    let key = checked_key(&context.device_key).map_err(|_| EnrollmentError::Key)?;
    // Administrative authority and operation authorship are distinct keys.
    if key.to_bytes() == anchor.key.to_bytes() {
        return Err(EnrollmentError::Key);
    }
    Ok(key)
}

/// Candidate fixed-width framing, separate from operation author proofs.
/// No ambiguous concatenation, caller-selected domain or implicit scope.
pub fn enrollment_signing_message(
    anchor: &EnrollmentAnchor,
    context: &EnrollmentContext,
    signer: EnrollmentSigner,
) -> Result<Vec<u8>, EnrollmentError> {
    validate(anchor, context)?;
    let domain = match signer {
        EnrollmentSigner::Device => DEVICE_DOMAIN,
        EnrollmentSigner::Authority => OWNER_DOMAIN,
    };
    let mut bytes = Vec::with_capacity(domain.len() + 16 * 5 + 32 * 4);
    bytes.extend_from_slice(domain);
    bytes.extend_from_slice(context.scope.library.as_bytes());
    bytes.extend_from_slice(context.scope.epoch.as_bytes());
    bytes.extend_from_slice(context.authority.0.as_bytes());
    bytes.extend_from_slice(context.device.0.as_bytes());
    bytes.extend_from_slice(context.origin.as_bytes());
    bytes.extend_from_slice(anchor.key.as_bytes());
    bytes.extend_from_slice(&context.device_key);
    bytes.extend_from_slice(&context.challenge);
    bytes.extend_from_slice(&context.transcript_hash);
    Ok(bytes)
}

#[derive(Debug, Clone, Copy)]
pub struct EnrollmentEvidence {
    pub context: EnrollmentContext,
    pub device_signature: [u8; 64],
    pub authority_signature: [u8; 64],
}

/// A checked observation, not an admission capability. The original signed
/// evidence must be retained for later atomic membership/nonce checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedEnrollment {
    context: EnrollmentContext,
}

impl CheckedEnrollment {
    pub fn context(&self) -> &EnrollmentContext {
        &self.context
    }
}

/// Require independent expected context and both role-separated signatures.
/// Identical evidence can verify twice: only future durable challenge
/// consumption, current epoch and roster checks may authorize enrollment.
pub fn check_enrollment(
    anchor: &EnrollmentAnchor,
    expected: &EnrollmentContext,
    evidence: &EnrollmentEvidence,
) -> Result<CheckedEnrollment, EnrollmentError> {
    if expected != &evidence.context {
        return Err(EnrollmentError::Mismatch);
    }
    let device_key = validate(anchor, expected)?;
    let device_message = enrollment_signing_message(anchor, expected, EnrollmentSigner::Device)?;
    device_key.verify_strict(&device_message, &Signature::from_bytes(&evidence.device_signature))
        .map_err(|_| EnrollmentError::DeviceSignature)?;
    let owner_message = enrollment_signing_message(anchor, expected, EnrollmentSigner::Authority)?;
    anchor.key.verify_strict(&owner_message, &Signature::from_bytes(&evidence.authority_signature))
        .map_err(|_| EnrollmentError::AuthoritySignature)?;
    Ok(CheckedEnrollment { context: *expected })
}
