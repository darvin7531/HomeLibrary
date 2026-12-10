//! Local signed replication entry points; no transport access control yet.
use super::{Library, enrollment::ledger_error};
use crate::{Error, Result, history::{JournalReceipt, OpId}, mixed_journal::decode_mixed,
    replication::{EnrollmentAnchor, EpochRosterDraft, SignedOperation}};
use std::collections::BTreeMap;
use uuid::Uuid;

impl Library {
    pub fn replication_roster(&self, anchor: EnrollmentAnchor) -> Result<EpochRosterDraft> {
        self.enrollment_ledger(anchor)?.replication_roster().map_err(ledger_error)
    }

    /// Verify against locally committed membership, stage exact signatures,
    /// then materialize original canonical records through the existing E1
    /// transaction. A successful receipt confirms storage, not semantic ACK.
    pub fn receive_signed_operations(&mut self, anchor: EnrollmentAnchor, input: &[SignedOperation])
        -> Result<JournalReceipt> {
        SignedOperation::check_bounds(input)?;
        let scope = anchor.scope();
        let mut ledger = self.enrollment_ledger(anchor)?;
        let checked = ledger.check_signed(input).map_err(ledger_error)?;
        let local = Uuid::parse_str(&self.identity()?.origin_id)
            .map_err(|_| Error::Integrity("invalid local origin".into()))?;
        let existing = self.replication_inventory(scope)?;
        for (op, verified) in input.iter().zip(&checked) {
            let id = verified.id.operation;
            if id.origin == local { return Err(Error::Invalid("received operation claims local origin".into())); }
            if existing.get(&id).is_some_and(|old| old != &op.record) {
                return Err(Error::Integrity("conflicting immutable operation".into()));
            }
        }
        ledger.stage_signed(input).map_err(ledger_error)?;
        let records = input.iter().map(|op| op.record.clone()).collect::<Vec<_>>();
        self.mixed_store(scope, &records)
    }

    /// A relay page contains only original signed records also present in
    /// canonical storage. A staged but not materialized record blocks the
    /// page; retry receive to finish it. No unsigned E1 record is exported.
    pub fn signed_operation_page(&self, anchor: EnrollmentAnchor, origin: Uuid, after: u64, limit: usize)
        -> Result<Vec<SignedOperation>> {
        let scope = anchor.scope();
        let ledger = self.enrollment_ledger(anchor)?;
        let page = ledger.signed_page(origin, after, limit).map_err(ledger_error)?;
        let existing = self.replication_inventory(scope)?;
        for op in &page {
            let id = decode_mixed(scope, &op.record).map_err(|e| Error::Integrity(e.to_string()))?.id();
            if existing.get(&id) != Some(&op.record) {
                return Err(Error::Integrity("signed evidence is not materialized; retry receive".into()));
            }
        }
        Ok(page)
    }

    fn replication_inventory(&self, scope: crate::history::Scope) -> Result<BTreeMap<OpId, Vec<u8>>> {
        self.mixed_records(scope)?.into_iter().map(|record| {
            let id = decode_mixed(scope, &record).map_err(|e| Error::Integrity(e.to_string()))?.id();
            Ok((id, record))
        }).collect()
    }
}
