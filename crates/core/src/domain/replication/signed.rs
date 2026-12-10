//! Durable detached evidence and bounded relay pages in the local trust ledger.
//! No network session or accepted/projection ACK.
use super::{AuthorKeysetDraft, AuthorProof, CheckedAuthorProof, DeviceId,
    EnrollmentLedger, EnrollmentLedgerError as E, EpochRosterDraft};
use crate::{history::{MAX_INTEGER, MAX_JOURNAL_BATCH, MAX_JOURNAL_RECORDS},
    mixed_journal::{MAX_MIXED_BATCH_BYTES, MAX_MIXED_RECORD_BYTES}};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) const SCHEMA: &str = "CREATE TABLE signed_operation (
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    author BLOB NOT NULL CHECK(length(author)=16),
    record BLOB NOT NULL CHECK(length(record)>0),
    signature BLOB NOT NULL CHECK(length(signature)=64),
    PRIMARY KEY(origin,seq)
) STRICT, WITHOUT ROWID;";
const MAX_EVIDENCE_BYTES: i64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedOperation {
    pub author: DeviceId,
    pub record: Vec<u8>,
    pub signature: [u8; 64],
}

impl SignedOperation {
    fn proof(&self) -> AuthorProof<'_> {
        AuthorProof { author: self.author, record: &self.record, signature: self.signature }
    }
    pub fn check_bounds(input: &[Self]) -> crate::Result<()> {
        if input.is_empty() || input.len() > MAX_JOURNAL_BATCH {
            return Err(crate::Error::Invalid("signed operation batch count".into()));
        }
        let mut remaining = MAX_MIXED_BATCH_BYTES;
        for op in input {
            if op.record.is_empty() || op.record.len() > MAX_MIXED_RECORD_BYTES || op.record.len() > remaining {
                return Err(crate::Error::Invalid("signed operation batch bytes".into()));
            }
            remaining -= op.record.len();
        }
        Ok(())
    }
}

impl EnrollmentLedger {
    fn roster_and_keys(&self) -> Result<(EpochRosterDraft, AuthorKeysetDraft), E> {
        let mut roster = EpochRosterDraft { scope: self.anchor.scope(), authority: self.anchor.authority(),
            origins: BTreeMap::new() };
        let mut keys = BTreeMap::new();
        for evidence in self.members()? {
            let c = evidence.context;
            if roster.origins.insert(c.device, c.origin).is_some() ||
                keys.insert(c.device, c.device_key).is_some() {
                return Err(E::Collision);
            }
        }
        let set = AuthorKeysetDraft::new(roster.clone(), keys)?;
        Ok((roster, set))
    }

    pub fn replication_roster(&self) -> Result<EpochRosterDraft, E> {
        Ok(self.roster_and_keys()?.0)
    }

    pub fn check_signed(&self, input: &[SignedOperation]) -> Result<Vec<CheckedAuthorProof>, E> {
        SignedOperation::check_bounds(input).map_err(|_| E::Capacity)?;
        let (_, set) = self.roster_and_keys()?;
        let proofs: Vec<_> = input.iter().map(SignedOperation::proof).collect();
        Ok(set.check_batch(&proofs)?)
    }

    /// Stage a verified batch durably before materializing into library.db.
    /// This is not a storage ACK. Exact retry recovers an interrupted second
    /// phase. Original bytes and signatures never change.
    pub fn stage_signed(&mut self, input: &[SignedOperation]) -> Result<(), E> {
        let checked = self.check_signed(input)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut count, mut bytes): (i64, i64) = tx.query_row(
            "SELECT count(*),coalesce(sum(length(record)),0) FROM signed_operation", [],
            |r| Ok((r.get(0)?, r.get(1)?)))?;
        if count > MAX_JOURNAL_RECORDS as i64 || bytes > MAX_EVIDENCE_BYTES {
            return Err(E::Capacity);
        }
        type Stored = (Vec<u8>, Vec<u8>, Vec<u8>);
        for (op, verified) in input.iter().zip(checked) {
            let id = verified.id.operation;
            let origin = &id.origin.as_bytes()[..];
            let seq = id.seq as i64;
            let old: Option<Stored> = tx.query_row(
                "SELECT author,record,signature FROM signed_operation WHERE origin=?1 AND seq=?2",
                params![origin, seq], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            if let Some((author, record, signature)) = old {
                if author.as_slice() != op.author.0.as_bytes() || record != op.record ||
                    signature.as_slice() != op.signature {
                    return Err(E::OperationConflict);
                }
                continue;
            }
            count += 1;
            bytes += op.record.len() as i64;
            if count > MAX_JOURNAL_RECORDS as i64 || bytes > MAX_EVIDENCE_BYTES {
                return Err(E::Capacity);
            }
            tx.execute("INSERT INTO signed_operation VALUES (?1,?2,?3,?4,?5)",
                params![origin,seq,&op.author.0.as_bytes()[..],&op.record,&op.signature[..]])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Evidence page only; Library must also confirm exact canonical rows.
    pub fn signed_page(&self, origin: Uuid, after: u64, limit: usize) -> Result<Vec<SignedOperation>, E> {
        if origin.is_nil() || after > MAX_INTEGER || !(1..=MAX_JOURNAL_BATCH).contains(&limit) {
            return Err(E::Capacity);
        }
        let (roster, set) = self.roster_and_keys()?;
        if !roster.origins.values().any(|id| *id == origin) { return Err(E::Context); }
        let mut stmt = self.conn.prepare("SELECT seq,author,record,signature FROM signed_operation
            WHERE origin=?1 AND seq>?2 ORDER BY seq LIMIT ?3")?;
        let mut rows = stmt.query(params![&origin.as_bytes()[..],after as i64,limit as i64])?;
        let mut remaining = MAX_MIXED_BATCH_BYTES;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let author: Vec<u8> = row.get(1)?;
            let record: Vec<u8> = row.get(2)?;
            let signature: Vec<u8> = row.get(3)?;
            if record.is_empty() || record.len() > MAX_MIXED_RECORD_BYTES { return Err(E::Context); }
            if record.len() > remaining { break; }
            let op = SignedOperation {
                author: DeviceId(Uuid::from_slice(&author).map_err(|_| E::Context)?),
                record, signature: signature.try_into().map_err(|_| E::Context)?,
            };
            let checked = set.check(op.proof())?;
            if checked.id.operation.origin != origin || i64::try_from(checked.id.operation.seq).ok() != Some(seq) {
                return Err(E::Context);
            }
            remaining -= op.record.len();
            result.push(op);
        }
        Ok(result)
    }
}
