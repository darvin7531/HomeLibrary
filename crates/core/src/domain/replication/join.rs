//! Explicit empty-node join; never an implicit library merge.
use super::{check_enrollment, EnrollmentAnchor, EnrollmentEvidence, EnrollmentContext,
    EnrollmentLedgerError as E, MAX_EPOCH_MEMBERS};
use std::collections::BTreeSet;
use uuid::Uuid;

/// Caller must independently approve the anchor, local expected context,
/// profile and complete current roster in an authenticated pairing flow.
/// No transport, roster freshness or profile authentication is provided here.
#[derive(Debug, Clone)]
pub struct SharedLibraryJoin {
    pub profile: Uuid,
    pub local: EnrollmentContext,
    pub members: Vec<EnrollmentEvidence>,
}
impl SharedLibraryJoin {
    pub fn validate(&self, anchor: &EnrollmentAnchor) -> Result<(), E> {
        if self.profile.is_nil() || self.members.is_empty() || self.members.len() > MAX_EPOCH_MEMBERS {
            return Err(E::Context);
        }
        let mut devices = BTreeSet::new();
        let mut origins = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let mut challenges = BTreeSet::new();
        let mut own = false;
        for evidence in &self.members {
            let c = evidence.context;
            check_enrollment(anchor, &c, evidence)?;
            if !devices.insert(c.device) || !origins.insert(c.origin) ||
                !keys.insert(c.device_key) || !challenges.insert(c.challenge) {
                return Err(E::Collision);
            }
            if c == self.local { own = true; }
        }
        if !own { return Err(E::Context); }
        Ok(())
    }
}
