//! Experimental Ed25519 detached authorship proof for exact canonical bytes.
//! Caller-provided roster is NOT trusted membership. A successful check only
//! establishes a signature under that explicit candidate key binding.
use super::{DeviceId,EpochRosterDraft,ScopedOperationId};
use crate::{history::MAX_JOURNAL_BATCH,mixed_journal::{decode_mixed,MAX_MIXED_BATCH_BYTES,MAX_MIXED_RECORD_BYTES}};
use curve25519_dalek::edwards::EdwardsPoint;
use ed25519_dalek::{Signature,VerifyingKey};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;

const DOMAIN:&[u8]=b"HomeLibrary/operation-author/v1\0";

#[derive(Debug,Error,PartialEq,Eq)]
pub enum AuthorProofError{
    #[error("invalid proposed key roster")]
    Roster,
    #[error("invalid or weak Ed25519 public key")]
    Key,
    #[error("record author is not bound to this origin in the proposed roster")]
    Origin,
    #[error("invalid canonical operation or wrong scope")]
    Record,
    #[error("invalid author signature")]
    Signature,
    #[error("author proof exceeds bounded batch capacity")]
    Capacity,
    #[error("duplicate operation identity in author proof batch")]
    Duplicate,
}

/// Validated public keys for a proposed roster. Does not verify that the
/// owner approved the roster, that the epoch is current, or that a relay
/// is authenticated. Never use as an admission credential.
#[derive(Debug,Clone)]
pub struct AuthorKeysetDraft{
    roster:EpochRosterDraft,
    keys:BTreeMap<DeviceId,VerifyingKey>,
}
pub(super) fn checked_key(bytes:&[u8;32])->Result<VerifyingKey,AuthorProofError>{
    let key=VerifyingKey::from_bytes(bytes).map_err(|_|AuthorProofError::Key)?;
    let point:EdwardsPoint=key.to_edwards();
    if key.is_weak()||!point.is_torsion_free()||point.compress().as_bytes()!=bytes{
        return Err(AuthorProofError::Key);
    }
    Ok(key)
}
impl AuthorKeysetDraft{
    pub fn new(roster:EpochRosterDraft,keys:BTreeMap<DeviceId,[u8;32]>)
        ->Result<Self,AuthorProofError>{
        roster.validate().map_err(|_|AuthorProofError::Roster)?;
        if keys.len()!=roster.origins.len()||keys.keys().ne(roster.origins.keys()){
            return Err(AuthorProofError::Roster);
        }
        let mut unique=BTreeSet::new();
        let mut parsed=BTreeMap::new();
        for (device,bytes) in keys{
            let key=checked_key(&bytes)?;
            if !unique.insert(bytes){return Err(AuthorProofError::Roster);}
            parsed.insert(device,key);
        }
        Ok(Self{roster,keys:parsed})
    }

    /// Check a detached proof without consulting the sender/relay address.
    /// No storage write, deduplication against durable data, authorization,
    /// replay acceptance, or ACK is implied.
    pub fn check(&self,proof:AuthorProof<'_>)->Result<CheckedAuthorProof,AuthorProofError>{
        let (id,message)=message(&self.roster,proof.author,proof.record)?;
        let key=self.keys.get(&proof.author).ok_or(AuthorProofError::Origin)?;
        let signature=Signature::from_bytes(&proof.signature);
        key.verify_strict(&message,&signature).map_err(|_|AuthorProofError::Signature)?;
        Ok(CheckedAuthorProof{author:proof.author,id})
    }

    /// All-or-nothing bounded observation. Each entry is individually
    /// verified (no probabilistic batch verification). No duplicate IDs
    /// within this input; durable duplicate/equivocation checks are later.
    pub fn check_batch(&self,proofs:&[AuthorProof<'_>])->Result<Vec<CheckedAuthorProof>,AuthorProofError>{
        if proofs.is_empty()||proofs.len()>MAX_JOURNAL_BATCH{return Err(AuthorProofError::Capacity);}
        let mut remaining=MAX_MIXED_BATCH_BYTES;
        for proof in proofs{
            if proof.record.is_empty()||proof.record.len()>MAX_MIXED_RECORD_BYTES||
                proof.record.len()>remaining{return Err(AuthorProofError::Capacity);}
            remaining-=proof.record.len();
        }
        let mut seen=BTreeSet::new();
        let mut result=Vec::with_capacity(proofs.len());
        for &proof in proofs{
            let checked=self.check(proof)?;
            if !seen.insert(checked.id.operation){return Err(AuthorProofError::Duplicate);}
            result.push(checked);
        }
        Ok(result)
    }
}

/// Borrowed evidence; public keys never come from the proof itself.
#[derive(Debug,Clone,Copy)]
pub struct AuthorProof<'a>{
    pub author:DeviceId,
    pub record:&'a [u8],
    pub signature:[u8;64],
}

/// A report, not a capability. It deliberately does not own the bytes.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct CheckedAuthorProof{
    pub author:DeviceId,
    pub id:ScopedOperationId,
}

fn message(roster:&EpochRosterDraft,author:DeviceId,record:&[u8])
    ->Result<(ScopedOperationId,Vec<u8>),AuthorProofError>{
    if record.is_empty()||record.len()>MAX_MIXED_RECORD_BYTES{return Err(AuthorProofError::Capacity);}
    let op=decode_mixed(roster.scope,record).map_err(|_|AuthorProofError::Record)?;
    let operation=op.id();
    if roster.origins.get(&author)!=Some(&operation.origin){return Err(AuthorProofError::Origin);}
    let mut bytes=Vec::with_capacity(DOMAIN.len()+16*3+4+record.len());
    bytes.extend_from_slice(DOMAIN);
    bytes.extend_from_slice(roster.scope.library.as_bytes());
    bytes.extend_from_slice(roster.scope.epoch.as_bytes());
    bytes.extend_from_slice(author.0.as_bytes());
    bytes.extend_from_slice(&(record.len() as u32).to_be_bytes());
    bytes.extend_from_slice(record);
    Ok((ScopedOperationId{scope:roster.scope,operation},bytes))
}

/// Candidate application message framing, not a custom signature algorithm.
/// Does not authorize a signing key or promote unsigned E1 history. The
/// platform signer/key lifecycle and durable authoring transaction are open.
pub fn author_signing_message(roster:&EpochRosterDraft,author:DeviceId,record:&[u8])
    ->Result<Vec<u8>,AuthorProofError>{
    roster.validate().map_err(|_|AuthorProofError::Roster)?;
    message(roster,author,record).map(|(_,bytes)|bytes)
}

