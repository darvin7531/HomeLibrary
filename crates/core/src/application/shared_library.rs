//! Join an empty device and author new signed operations through existing
//! guarded E1 commands. No key generation, storage or remote admission.
use super::{Library, enrollment::{configured, ledger_error}};
use crate::{Error, Result, history::{LocalHistoryCommand, encode_operation},
    catalog::LocalCatalogCommand, mixed_journal::{MixedOperation, encode_mixed},
    replication::{EnrollmentAnchor, EnrollmentLedger, SharedLibraryJoin, SignedOperation,
        DeviceId, EpochRosterDraft, author_signing_message}};
use ed25519_dalek::{Signer, SigningKey};
use rusqlite::{Connection, OpenFlags};
use uuid::Uuid;

impl Library {
    /// Explicit local approval only. Never replace a populated root.
    /// The local origin stays unique; only library/profile and active epoch
    /// are set to the independently approved shared identity.
    pub fn join_shared_library(&mut self, anchor: EnrollmentAnchor, plan: &SharedLibraryJoin) -> Result<()> {
        plan.validate(&anchor).map_err(ledger_error)?;
        let scope = anchor.scope();
        let joined = self.db.join_preflight(scope, plan.profile, plan.local.origin)?;
        let path = self.root.join("enrollment.db");
        let marker = self.root.join(".enrollment-initialized");
        if !joined {
            if self.root.join("media-bookmarks.db").try_exists()? || self.root.join("local-media.db").try_exists()? || self.root.join("media").try_exists()?{
                return Err(Error::Invalid("join root contains generic local media evidence".into()));
            }
            for directory in ["objects","staging"] {
                if std::fs::read_dir(self.root.join(directory))?.next().is_some() {
                    return Err(Error::Invalid("join root contains local file evidence".into()));
                }
            }
        }
        let mut ledger = if marker.try_exists()? {
            let conn = configured(Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_WRITE)?)?;
            EnrollmentLedger::reopen(conn,anchor).map_err(ledger_error)?
        } else {
            if joined || path.try_exists()? {
                return Err(Error::Integrity("join trust state requires explicit recovery".into()));
            }
            let flag = std::fs::OpenOptions::new().write(true).create_new(true).open(marker)?;
            flag.sync_all()?;
            crate::storage::sync_dir(&self.root)?;
            EnrollmentLedger::initialize(configured(Connection::open(&path)?)?,anchor).map_err(ledger_error)?
        };
        ledger.bootstrap_members(plan).map_err(ledger_error)?;
        drop(ledger);
        crate::storage::sync_dir(&self.root)?;
        self.db.join_empty_scope(scope,plan.profile,plan.local.origin)
    }

    fn local_signer(&self, anchor: EnrollmentAnchor, device: DeviceId, key: &SigningKey)
        -> Result<(EnrollmentLedger, EpochRosterDraft)> {
        let ledger = self.enrollment_ledger(anchor)?;
        let local = Uuid::parse_str(&self.identity()?.origin_id)
            .map_err(|_| Error::Integrity("invalid local origin".into()))?;
        if !ledger.members().map_err(ledger_error)?.iter().any(|e|
            e.context.device == device && e.context.origin == local &&
            e.context.device_key == key.verifying_key().to_bytes()) {
            return Err(Error::Invalid("signer is not the enrolled local device".into()));
        }
        let roster = ledger.replication_roster().map_err(ledger_error)?;
        Ok((ledger,roster))
    }

    /// Stage a new signature before the existing canonical transaction commits.
    /// A retry of an old unsigned E1 request is refused, not retro-signed.
    pub fn append_signed_history(&mut self, anchor: EnrollmentAnchor, device: DeviceId,
        key: &SigningKey, request: Uuid, command: &LocalHistoryCommand) -> Result<SignedOperation> {
        let (mut ledger,roster) = self.local_signer(anchor,device,key)?;
        let mut result = None;
        self.db.history_append_observed(roster.scope,request,command,|op,new| {
            let bytes=encode_operation(op).map_err(|e|Error::Invalid(e.to_string()))?;
            result=Some(sign_new(&mut ledger,&roster,device,key,bytes,op.id.seq,new)?);
            Ok(())
        })?;
        result.ok_or_else(||Error::Integrity("signed author receipt missing".into()))
    }

    pub fn append_signed_catalog(&mut self, anchor: EnrollmentAnchor, device: DeviceId,
        key: &SigningKey, request: Uuid, command: &LocalCatalogCommand) -> Result<SignedOperation> {
        let (mut ledger,roster) = self.local_signer(anchor,device,key)?;
        let mut result = None;
        self.db.catalog_append_observed(roster.scope,request,command,|op,new| {
            let bytes=encode_mixed(&MixedOperation::Catalog(op.clone())).map_err(|e|Error::Invalid(e.to_string()))?;
            result=Some(sign_new(&mut ledger,&roster,device,key,bytes,op.fact.id.seq,new)?);
            Ok(())
        })?;
        result.ok_or_else(||Error::Integrity("signed author receipt missing".into()))
    }
}

fn sign_new(ledger:&mut EnrollmentLedger,roster:&EpochRosterDraft,device:DeviceId,key:&SigningKey,
    record:Vec<u8>,seq:u64,new:bool)->Result<SignedOperation> {
    let origin=*roster.origins.get(&device).ok_or_else(||Error::Invalid("unknown local signer".into()))?;
    if !new {
        let page=ledger.signed_page(origin,seq-1,1).map_err(ledger_error)?;
        return page.into_iter().next().filter(|op|op.record==record && op.author==device)
            .ok_or_else(||Error::Invalid("existing unsigned request cannot be retro-signed".into()));
    }
    let message=author_signing_message(roster,device,&record).map_err(|e|Error::Invalid(e.to_string()))?;
    let op=SignedOperation{author:device,record,signature:key.sign(&message).to_bytes()};
    ledger.stage_signed(std::slice::from_ref(&op)).map_err(ledger_error)?;
    Ok(op)
}
