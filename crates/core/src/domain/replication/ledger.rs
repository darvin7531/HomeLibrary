//! Isolated SQLite enrollment ledger experiment; NOT the main Library database.
//! No network, trusted genesis, epoch transitions or production admission.
use super::{check_enrollment, enrollment_signing_message, EnrollmentAnchor,
    EnrollmentContext, EnrollmentError, EnrollmentEvidence, EnrollmentSigner, MAX_EPOCH_MEMBERS};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use thiserror::Error;

const MAX_CONFIRMATIONS: i64 = 256;
const MAX_TTL_SECONDS: i64 = 600;

#[derive(Debug, Error)]
pub enum EnrollmentLedgerError {
    #[error("invalid or foreign ledger anchor/schema")]
    Ledger,
    #[error("invalid confirmation lifetime or local clock rollback")]
    Time,
    #[error("confirmation already exists or is not pending")]
    State,
    #[error("confirmation not found or does not match stored context")]
    Context,
    #[error("enrollment identity or key already committed")]
    Collision,
    #[error("enrollment ledger capacity exhausted")]
    Capacity,
    #[error("conflicting signed operation evidence")]
    OperationConflict,
    #[error(transparent)]
    Author(#[from] super::AuthorProofError),
    #[error(transparent)]
    Proof(#[from] EnrollmentError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrollmentReceipt {
    Committed,
    ExactRetry,
}

/// Owned, dedicated SQLite connection; caller is responsible for a trusted
/// local path and independently verified anchor. The main library schema is
/// never used. Receipts are not credentials or current membership proof.
pub struct EnrollmentLedger {
    pub(super) conn: Connection,
    pub(super) anchor: EnrollmentAnchor,
}

impl EnrollmentLedger {
    /// Explicit initialization only, refusing any nonempty SQLite schema.
    pub fn initialize(mut conn: Connection, anchor: EnrollmentAnchor) -> Result<Self, EnrollmentLedgerError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let objects: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'", [], |r| r.get(0))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let app_id: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if objects != 0 || version != 0 || app_id != 0 {
            return Err(EnrollmentLedgerError::Ledger);
        }
        tx.execute_batch("CREATE TABLE enrollment_meta (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            anchor BLOB NOT NULL CHECK(length(anchor)=80),
            clock_floor INTEGER NOT NULL CHECK(clock_floor>=0)
        ) STRICT;
        CREATE TABLE enrollment_confirmation (
            challenge BLOB PRIMARY KEY NOT NULL CHECK(length(challenge)=32),
            context BLOB NOT NULL,
            device BLOB NOT NULL CHECK(length(device)=16),
            origin BLOB NOT NULL CHECK(length(origin)=16),
            device_key BLOB NOT NULL CHECK(length(device_key)=32),
            expires INTEGER NOT NULL CHECK(expires>0),
            state INTEGER NOT NULL CHECK(state IN (0,1,2,3)),
            device_sig BLOB,
            authority_sig BLOB,
            CHECK ((state=1 AND device_sig IS NOT NULL AND authority_sig IS NOT NULL
              AND length(device_sig)=64 AND length(authority_sig)=64)
              OR (state IN (0,2,3) AND device_sig IS NULL AND authority_sig IS NULL))
        ) STRICT;
        CREATE UNIQUE INDEX enrolled_device ON enrollment_confirmation(device) WHERE state=1;
        CREATE UNIQUE INDEX enrolled_origin ON enrollment_confirmation(origin) WHERE state=1;
        CREATE UNIQUE INDEX enrolled_key ON enrollment_confirmation(device_key) WHERE state=1;")?;
        tx.execute("INSERT INTO enrollment_meta VALUES(1,?1,0)", [anchor.pin_bytes()])?;
        tx.execute_batch(super::signed::SCHEMA)?;
        tx.pragma_update(None, "user_version", 2)?;
        tx.pragma_update(None, "application_id", 0x484c454eu32)?;
        tx.commit()?;
        Ok(Self { conn, anchor })
    }

    /// Reopen is never initialization. Reject foreign/missing anchor or
    /// unknown schema. No downgrade or automatic trust recovery.
    pub fn reopen(mut conn: Connection, anchor: EnrollmentAnchor) -> Result<Self, EnrollmentLedgerError> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let app_id: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if !matches!(version, 1 | 2) || app_id != 0x484c454e {
            return Err(EnrollmentLedgerError::Ledger);
        }
        let stored: Vec<u8> = conn.query_row("SELECT anchor FROM enrollment_meta WHERE singleton=1", [], |r| r.get(0))?;
        if stored != anchor.pin_bytes() {
            return Err(EnrollmentLedgerError::Ledger);
        }
        if version == 1 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(super::signed::SCHEMA)?;
            tx.pragma_update(None, "user_version", 2)?;
            tx.commit()?;
        }
        Ok(Self { conn, anchor })
    }

    /// Persist the independently reviewed expected context before accepting
    /// evidence. Challenge generation/transport are outside this experiment.
    pub fn begin(&mut self, context: &EnrollmentContext, now: i64, expires: i64) -> Result<(), EnrollmentLedgerError> {
        if now <= 0 || expires <= now || expires - now > MAX_TTL_SECONDS {
            return Err(EnrollmentLedgerError::Time);
        }
        let message = enrollment_signing_message(&self.anchor, context, EnrollmentSigner::Device)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        advance_clock(&tx, now)?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM enrollment_confirmation WHERE challenge=?1)", [&context.challenge[..]], |r| r.get(0))?;
        if exists { return Err(EnrollmentLedgerError::State); }
        let count: i64 = tx.query_row("SELECT count(*) FROM enrollment_confirmation", [], |r| r.get(0))?;
        if count >= MAX_CONFIRMATIONS { return Err(EnrollmentLedgerError::Capacity); }
        tx.execute("INSERT INTO enrollment_confirmation
            (challenge,context,device,origin,device_key,expires,state)
            VALUES(?1,?2,?3,?4,?5,?6,0)",
            params![&context.challenge[..],message,&context.device.0.as_bytes()[..],
            &context.origin.as_bytes()[..],&context.device_key[..],expires])?;
        tx.commit()?;
        Ok(())
    }

    /// A valid proof is not sufficient: exact stored expected context,
    /// unexpired pending challenge, unique committed identities, and atomic
    /// retention of signatures are required. No partial state on failure.
    pub fn commit(&mut self, expected: &EnrollmentContext, evidence: &EnrollmentEvidence, now: i64)
        -> Result<EnrollmentReceipt, EnrollmentLedgerError>
    {
        check_enrollment(&self.anchor, expected, evidence)?;
        let message = enrollment_signing_message(&self.anchor, expected, EnrollmentSigner::Device)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        advance_clock(&tx, now)?;
        type Stored = (Vec<u8>, i64, i64, Option<Vec<u8>>, Option<Vec<u8>>);
        let row: Option<Stored> = tx.query_row("SELECT context,expires,state,device_sig,authority_sig
            FROM enrollment_confirmation WHERE challenge=?1", [&expected.challenge[..]],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        let (stored, expires, state, device_sig, authority_sig) = row.ok_or(EnrollmentLedgerError::Context)?;
        if stored != message { return Err(EnrollmentLedgerError::Context); }
        if state == 1 {
            if device_sig.as_deref() == Some(&evidence.device_signature[..])
                && authority_sig.as_deref() == Some(&evidence.authority_signature[..])
            {
                tx.commit()?;
                return Ok(EnrollmentReceipt::ExactRetry);
            }
            return Err(EnrollmentLedgerError::State);
        }
        if state != 0 { return Err(EnrollmentLedgerError::State); }
        if now >= expires {
            // Persist observed expiration and clock floor before returning
            // refusal; an observed expired challenge must never revive.
            tx.execute("UPDATE enrollment_confirmation SET state=3 WHERE challenge=?1 AND state=0", [&expected.challenge[..]])?;
            tx.commit()?;
            return Err(EnrollmentLedgerError::Time);
        }
        let collision: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM enrollment_confirmation
            WHERE state=1 AND (device=?1 OR origin=?2 OR device_key=?3))",
            params![&expected.device.0.as_bytes()[..],&expected.origin.as_bytes()[..],&expected.device_key[..]], |r| r.get(0))?;
        if collision { return Err(EnrollmentLedgerError::Collision); }
        let count: i64 = tx.query_row("SELECT count(*) FROM enrollment_confirmation WHERE state=1", [], |r| r.get(0))?;
        if count >= MAX_EPOCH_MEMBERS as i64 { return Err(EnrollmentLedgerError::Capacity); }
        let changed = tx.execute("UPDATE enrollment_confirmation SET state=1,device_sig=?2,authority_sig=?3
            WHERE challenge=?1 AND state=0", params![&expected.challenge[..],
            &evidence.device_signature[..],&evidence.authority_signature[..]])?;
        if changed != 1 { return Err(EnrollmentLedgerError::State); }
        tx.commit()?;
        Ok(EnrollmentReceipt::Committed)
    }

    /// Reconstruct and verify retained committed evidence for the device
    /// inventory. No remote session or current-epoch authorization implied.
    pub fn members(&self) -> Result<Vec<EnrollmentEvidence>, EnrollmentLedgerError> {
        let mut stmt = self.conn.prepare("SELECT challenge,context,device,origin,device_key,device_sig,authority_sig
            FROM enrollment_confirmation WHERE state=1 ORDER BY device LIMIT ?1")?;
        let mut rows = stmt.query([MAX_EPOCH_MEMBERS as i64 + 1])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            if result.len() >= MAX_EPOCH_MEMBERS {
                return Err(EnrollmentLedgerError::Capacity);
            }
            let challenge = fixed::<32>(row.get(0)?)?;
            let message: Vec<u8> = row.get(1)?;
            let device = uuid::Uuid::from_bytes(fixed::<16>(row.get(2)?)?);
            let origin = uuid::Uuid::from_bytes(fixed::<16>(row.get(3)?)?);
            let device_key = fixed::<32>(row.get(4)?)?;
            let transcript_hash = message.get(message.len().saturating_sub(32)..)
                .and_then(|bytes| bytes.try_into().ok()).ok_or(EnrollmentLedgerError::Context)?;
            let context = EnrollmentContext {
                scope: self.anchor.scope(), authority: self.anchor.authority(),
                device: super::DeviceId(device), origin, device_key, challenge, transcript_hash,
            };
            let evidence = EnrollmentEvidence {
                context, device_signature: fixed::<64>(row.get(5)?)?,
                authority_signature: fixed::<64>(row.get(6)?)?,
            };
            if enrollment_signing_message(&self.anchor, &context, EnrollmentSigner::Device)? != message {
                return Err(EnrollmentLedgerError::Context);
            }
            check_enrollment(&self.anchor, &context, &evidence)?;
            result.push(evidence);
        }
        Ok(result)
    }

    /// Import an explicitly approved membership snapshot into an empty
    /// ledger. Certificate signatures do not establish roster freshness;
    /// the authenticated pairing coordinator must approve this exact set.
    pub fn bootstrap_members(&mut self, plan: &super::SharedLibraryJoin) -> Result<(), EnrollmentLedgerError> {
        plan.validate(&self.anchor)?;
        let existing = self.members()?;
        if !existing.is_empty() {
            if existing.len() == plan.members.len() && existing.iter().all(|a| plan.members.iter().any(|b|
                a.context == b.context && a.device_signature == b.device_signature &&
                a.authority_signature == b.authority_signature)) {
                return Ok(());
            }
            return Err(EnrollmentLedgerError::State);
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count: i64 = tx.query_row("SELECT count(*) FROM enrollment_confirmation", [], |r| r.get(0))?;
        if count != 0 { return Err(EnrollmentLedgerError::State); }
        for evidence in &plan.members {
            let c = evidence.context;
            let message = enrollment_signing_message(&self.anchor, &c, EnrollmentSigner::Device)?;
            tx.execute("INSERT INTO enrollment_confirmation
                (challenge,context,device,origin,device_key,expires,state,device_sig,authority_sig)
                VALUES(?1,?2,?3,?4,?5,1,1,?6,?7)",
                params![&c.challenge[..],message,&c.device.0.as_bytes()[..],&c.origin.as_bytes()[..],
                    &c.device_key[..],&evidence.device_signature[..],&evidence.authority_signature[..]])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Local cancellation, never remote authorization; retained tombstone.
    pub fn cancel(&mut self, challenge: [u8;32], now: i64) -> Result<(), EnrollmentLedgerError> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        advance_clock(&tx, now)?;
        let changed = tx.execute("UPDATE enrollment_confirmation SET state=2 WHERE challenge=?1 AND state=0", [&challenge[..]])?;
        if changed != 1 { return Err(EnrollmentLedgerError::State); }
        tx.commit()?;
        Ok(())
    }
}

/// Clock floor protects against rollback below a successful transaction.
/// A rejected/aborted transaction does not persist its observation. Not a
/// trusted clock or protection against restoration of an older DB.
fn advance_clock(tx: &Transaction<'_>, now: i64) -> Result<(), EnrollmentLedgerError> {
    let floor: i64 = tx.query_row("SELECT clock_floor FROM enrollment_meta WHERE singleton=1", [], |r| r.get(0))?;
    if now <= 0 || now < floor { return Err(EnrollmentLedgerError::Time); }
    tx.execute("UPDATE enrollment_meta SET clock_floor=?1 WHERE singleton=1", [now])?;
    Ok(())
}

fn fixed<const N: usize>(bytes: Vec<u8>) -> Result<[u8; N], EnrollmentLedgerError> {
    bytes.try_into().map_err(|_| EnrollmentLedgerError::Context)
}
