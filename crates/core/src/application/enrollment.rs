//! Local owner-only enrollment operations. Not exposed to network clients.
use super::Library;
use crate::{Error, Result, replication::{EnrollmentAnchor, EnrollmentContext,
    EnrollmentEvidence, EnrollmentLedger, EnrollmentLedgerError, EnrollmentReceipt}};
use rusqlite::{Connection, OpenFlags};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) fn ledger_error(error: EnrollmentLedgerError) -> Error {
    match error {
        EnrollmentLedgerError::Sql(e) => Error::Sqlite(e),
        EnrollmentLedgerError::Ledger => Error::Integrity(error.to_string()),
        _ => Error::Invalid(error.to_string()),
    }
}

fn now() -> Result<i64> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Invalid("local clock precedes Unix epoch".into()))?.as_secs();
    i64::try_from(seconds).map_err(|_| Error::Invalid("local clock out of range".into()))
}

pub(super) fn configured(conn: Connection) -> Result<Connection> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

impl Library {
    fn check_enrollment_scope(&self, anchor: &EnrollmentAnchor) -> Result<()> {
        if !self.history_scopes()?.iter().any(|entry| entry.active && entry.scope == anchor.scope()) {
            return Err(Error::Invalid("enrollment requires the current local history scope".into()));
        }
        Ok(())
    }

    /// Explicit local trust setup, never called during startup or restore.
    /// Must receive an independently authenticated anchor from local UI.
    /// If initialization is interrupted, refuse automatic recreation.
    pub fn initialize_enrollment(&mut self, anchor: EnrollmentAnchor) -> Result<()> {
        self.check_enrollment_scope(&anchor)?;
        let path = self.root.join("enrollment.db");
        let marker = self.root.join(".enrollment-initialized");
        if path.try_exists()? || marker.try_exists()? {
            return Err(Error::Invalid("enrollment already initialized or requires recovery".into()));
        }
        // Mark setup before DB creation so missing DB is not treated as fresh trust.
        let flag = std::fs::OpenOptions::new().write(true).create_new(true).open(marker)?;
        flag.sync_all()?;
        crate::storage::sync_dir(&self.root)?;
        let conn = configured(Connection::open(&path)?)?;
        let ledger = EnrollmentLedger::initialize(conn, anchor).map_err(ledger_error)?;
        drop(ledger);
        crate::storage::sync_dir(&self.root)?;
        Ok(())
    }

    pub(super) fn enrollment_ledger(&self, anchor: EnrollmentAnchor) -> Result<EnrollmentLedger> {
        self.check_enrollment_scope(&anchor)?;
        if !self.root.join(".enrollment-initialized").try_exists()? {
            return Err(Error::Invalid("local enrollment not initialized".into()));
        }
        let conn = configured(Connection::open_with_flags(self.root.join("enrollment.db"),
            OpenFlags::SQLITE_OPEN_READ_WRITE)?)?;
        EnrollmentLedger::reopen(conn, anchor).map_err(ledger_error)
    }

    /// Local owner-reviewed confirmation; remote callers must not control
    /// the expected context or request this operation directly.
    pub fn begin_enrollment(&mut self, anchor: EnrollmentAnchor, context: EnrollmentContext, ttl_seconds: u32) -> Result<()> {
        let start = now()?;
        let expires = start.checked_add(i64::from(ttl_seconds)).ok_or_else(|| Error::Invalid("enrollment expiry overflow".into()))?;
        self.enrollment_ledger(anchor)?.begin(&context, start, expires).map_err(ledger_error)
    }

    pub fn commit_enrollment(&mut self, anchor: EnrollmentAnchor, expected: EnrollmentContext,
        evidence: EnrollmentEvidence) -> Result<EnrollmentReceipt> {
        self.enrollment_ledger(anchor)?.commit(&expected, &evidence, now()?).map_err(ledger_error)
    }

    pub fn cancel_enrollment(&mut self, anchor: EnrollmentAnchor, challenge: [u8; 32]) -> Result<()> {
        self.enrollment_ledger(anchor)?.cancel(challenge, now()?).map_err(ledger_error)
    }

    /// Local verified membership inventory for the active scope. No session
    /// authority, relay permission or accepted-operation status is implied.
    pub fn enrollment_members(&self, anchor: EnrollmentAnchor) -> Result<Vec<EnrollmentEvidence>> {
        self.enrollment_ledger(anchor)?.members().map_err(ledger_error)
    }
}
