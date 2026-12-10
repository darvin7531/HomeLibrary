//! E2 offline trust-contract spike. No authentication, key handling,
//! membership persistence, network admission, or epoch activation.
//! These public draft values are untrusted proposals, never credentials.
use crate::{history::{Scope,OpId,MAX_INTEGER,MAX_JOURNAL_RECORDS},
    mixed_journal::{decode_mixed,replay_mixed,MAX_MIXED_RECORD_BYTES}};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;
use uuid::Uuid;

/// Provisional personal-library bound; not a wire negotiation.
pub const MAX_EPOCH_MEMBERS:usize=32;
pub const MAX_CLOSED_HISTORY_BYTES:usize=64*1024*1024;

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub struct DeviceId(pub Uuid);
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct AuthorityId(pub Uuid);

/// Proposed roster, not a certificate or verified membership chain.
/// Profile UUIDs and device names are deliberately absent.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct EpochRosterDraft{
    pub scope:Scope,
    pub authority:AuthorityId,
    /// One independent operation origin per enrolled device.
    pub origins:BTreeMap<DeviceId,Uuid>,
}
impl EpochRosterDraft{
    pub fn validate(&self)->Result<(),EpochReviewError>{
        if self.scope.library.is_nil()||self.scope.epoch.is_nil()||self.authority.0.is_nil()||
            self.origins.is_empty()||self.origins.len()>MAX_EPOCH_MEMBERS{
            return Err(EpochReviewError::Roster);
        }
        let mut seen=BTreeSet::new();
        for (device,origin) in &self.origins{
            if device.0.is_nil()||origin.is_nil()||!seen.insert(*origin){
                return Err(EpochReviewError::Roster);
            }
        }
        Ok(())
    }
}

/// Revocation-only transition proposal. Enrollment in an existing epoch
/// and authority recovery/rotation require a separate reviewed contract.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct EpochCloseDraft{
    pub old:EpochRosterDraft,
    pub next:EpochRosterDraft,
    /// Exact inclusive old-origin prefixes. Omitted origin contributes no
    /// facts to this baseline. Its unselected evidence must be retained.
    pub through:BTreeMap<Uuid,u64>,
}
impl EpochCloseDraft{
    pub fn validate(&self)->Result<usize,EpochReviewError>{
        self.old.validate()?;self.next.validate()?;
        if self.old.scope.library!=self.next.scope.library||
            self.old.scope.epoch==self.next.scope.epoch||
            self.old.authority!=self.next.authority||
            self.next.origins.len()>=self.old.origins.len()||
            self.next.origins.iter().any(|(device,origin)|self.old.origins.get(device)!=Some(origin)){
            return Err(EpochReviewError::Transition);
        }
        let origins:BTreeSet<_>=self.old.origins.values().copied().collect();
        if self.through.len()>MAX_EPOCH_MEMBERS{return Err(EpochReviewError::Capacity);}
        let mut count=0u64;
        for (origin,seq) in &self.through{
            if !origins.contains(origin)||!(1..=MAX_INTEGER).contains(seq){
                return Err(EpochReviewError::Boundary);
            }
            count=count.checked_add(*seq).ok_or(EpochReviewError::Capacity)?;
            if count>MAX_JOURNAL_RECORDS as u64{return Err(EpochReviewError::Capacity);}
        }
        Ok(count as usize)
    }
}

/// Structural and replay evidence only. Does not prove the source is
/// durable, authors are authenticated, or an authority approved the cut.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ClosedHistoryReview{
    pub scope:Scope,
    pub frontier:BTreeMap<Uuid,u64>,
    pub records:usize,
    pub payload_bytes:usize,
    /// Diagnostic digest of ordered exact records and scope; not a signature
    /// input specification and not a membership/provenance commitment.
    pub source_digest:[u8;32],
}
#[derive(Debug,Error,PartialEq,Eq)]
pub enum EpochReviewError{
    #[error("invalid proposed epoch roster")]
    Roster,
    #[error("invalid proposed revocation transition")]
    Transition,
    #[error("invalid proposed closed history boundary")]
    Boundary,
    #[error("closed history exceeds offline review capacity")]
    Capacity,
    #[error("closed history record is invalid")]
    Record,
    #[error("closed history does not exactly match the proposed prefix")]
    Inventory,
    #[error("closed history is not a complete causal replay")]
    IncompleteHistory,
}

/// Require exact *selected* original records, not just frontier claims.
/// Accept any arrival order; refuse extra records, duplicates, holes, unknown
/// origin, and incomplete/rejected/colliding reference replay. No input is
/// written, discarded from storage, re-signed, or promoted to a new epoch.
pub fn review_closed_history(plan:&EpochCloseDraft,records:&[Vec<u8>])
    ->Result<ClosedHistoryReview,EpochReviewError>{
    let count=plan.validate()?;
    if records.len()!=count{return Err(EpochReviewError::Inventory);}
    let mut total=0usize;
    for record in records{
        if record.is_empty()||record.len()>MAX_MIXED_RECORD_BYTES||
            record.len()>MAX_CLOSED_HISTORY_BYTES-total{
            return Err(EpochReviewError::Capacity);
        }
        total+=record.len();
    }
    let scope=plan.old.scope;
    let mut inventory=BTreeMap::new();
    for record in records{
        let op=decode_mixed(scope,record).map_err(|_|EpochReviewError::Record)?;
        let id=op.id();
        if !plan.through.get(&id.origin).is_some_and(|last|(1..=*last).contains(&id.seq))||
            inventory.insert(id,(record,op)).is_some(){
            return Err(EpochReviewError::Inventory);
        }
    }
    // Count + distinct IDs all inside the finite declared ranges proves
    // exact inventory without allocating every requested sequence slot.
    let mut hash=Sha256::new();
    hash.update(b"HomeLibrary/epoch-close-review/v1");
    hash.update(scope.library.as_bytes());hash.update(scope.epoch.as_bytes());
    for (id,(record,_)) in &inventory{
        hash.update(id.origin.as_bytes());hash.update(id.seq.to_be_bytes());
        hash.update((record.len() as u32).to_be_bytes());hash.update(Sha256::digest(record));
    }
    let state=replay_mixed(scope,inventory.into_values().map(|(_,op)|op))
        .map_err(|_|EpochReviewError::IncompleteHistory)?;
    if !state.is_complete()||state.frontier()!=&plan.through{
        return Err(EpochReviewError::IncompleteHistory);
    }
    Ok(ClosedHistoryReview{scope,frontier:plan.through.clone(),records:count,
        payload_bytes:total,source_digest:hash.finalize().into()})
}

/// Scoped operation identity for future protocol DTOs. Same origin/seq in
/// a different epoch is not the same operation. No author proof implied.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ScopedOperationId{
    pub scope:Scope,
    pub operation:OpId,
}

mod author;
pub use author::{AuthorProof,AuthorProofError,AuthorKeysetDraft,CheckedAuthorProof,author_signing_message};

mod enrollment;
pub use enrollment::{EnrollmentAnchor, EnrollmentContext, EnrollmentError, EnrollmentEvidence, EnrollmentSigner, CheckedEnrollment, check_enrollment, enrollment_signing_message};

mod ledger;
pub use ledger::{EnrollmentLedger, EnrollmentLedgerError, EnrollmentReceipt};

mod signed;
pub use signed::SignedOperation;

mod join;
pub use join::SharedLibraryJoin;
