use super::{RuntimeHandle, Ticket, queue::Lane};
use crate::{Result, replication::{EnrollmentAnchor, EnrollmentContext, EnrollmentEvidence, EnrollmentReceipt}};

impl RuntimeHandle {
    pub fn initialize_enrollment(&self, anchor: EnrollmentAnchor) -> Result<Ticket<()>> {
        self.submit(Lane::Control, move |lib| lib.initialize_enrollment(anchor))
    }

    pub fn begin_enrollment(&self, anchor: EnrollmentAnchor, context: EnrollmentContext, ttl_seconds: u32) -> Result<Ticket<()>> {
        self.submit(Lane::Control, move |lib| lib.begin_enrollment(anchor, context, ttl_seconds))
    }

    pub fn commit_enrollment(&self, anchor: EnrollmentAnchor, expected: EnrollmentContext,
        evidence: EnrollmentEvidence) -> Result<Ticket<EnrollmentReceipt>> {
        self.submit(Lane::Control, move |lib| lib.commit_enrollment(anchor, expected, evidence))
    }

    pub fn cancel_enrollment(&self, anchor: EnrollmentAnchor, challenge: [u8; 32]) -> Result<Ticket<()>> {
        self.submit(Lane::Control, move |lib| lib.cancel_enrollment(anchor, challenge))
    }

    pub fn enrollment_members(&self, anchor: EnrollmentAnchor) -> Result<Ticket<Vec<EnrollmentEvidence>>> {
        self.submit(Lane::Control, move |lib| lib.enrollment_members(anchor))
    }
}
