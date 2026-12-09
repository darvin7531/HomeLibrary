//! Versioned, disposable status evidence for a reference-checked shadow.
//! No I/O, no persisted authority and no fast cold-start path. Verification
//! rebuilds the reference from the actual source and compares every byte.
use super::{Facts, ShadowReplay, ShadowReplayError, collect, digest_and_size, replay_mixed};
use crate::{
    catalog::{CatalogError, EntityId, EntityKind},
    history::{OpId, Rejection, Scope},
    mixed_journal::{MixedOperation, MixedRejection, MixedReplay, ReplayBudget},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const FORMAT: &[u8] = b"HomeLibrary/projection/v1\0";
// Bump when reducer semantics or the meaning of a rejection changes, even
// if the byte layout itself remains unchanged.
const REDUCER_VERSION: u32 = 1;
const MAX_REVISION_BYTES: usize = 64 * 1024 * 1024;
type Result<T> = std::result::Result<T, ShadowReplayError>;

fn count(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&(value as u64).to_be_bytes());
}
fn key(out: &mut Vec<u8>, id: OpId) {
    out.extend_from_slice(id.origin.as_bytes());
    out.extend_from_slice(&id.seq.to_be_bytes());
}
fn keys(out: &mut Vec<u8>, ids: &BTreeSet<OpId>) {
    count(out, ids.len());
    for id in ids {
        key(out, *id);
    }
}
fn entity(out: &mut Vec<u8>, id: EntityId) {
    out.push(match id.kind {
        EntityKind::Work => 1,
        EntityKind::Edition => 2,
    });
    out.extend_from_slice(id.id.as_bytes());
}
fn rejection(out: &mut Vec<u8>, reason: &MixedRejection) -> Result<()> {
    match reason {
        MixedRejection::History(h) => {
            out.push(1);
            out.push(match h {
                Rejection::NotRunStart => 1,
                Rejection::OffsetOutsideSpace => 2,
                Rejection::InvalidSupersession => 3,
                Rejection::InvalidCoverage => 4,
                Rejection::InvalidChoice => 5,
            });
        }
        // Only Invalid is a semantic catalog rejection in reference replay.
        // Other CatalogError variants abort replay instead of producing status.
        MixedRejection::Catalog(CatalogError::Invalid(id, reason)) => {
            out.push(2);
            key(out, *id);
            count(out, reason.len());
            out.extend_from_slice(reason.as_bytes());
        }
        MixedRejection::Catalog(_) => {
            return Err(ShadowReplayError::Parity("unexpected catalog rejection in revision"));
        }
        MixedRejection::CrossDomainReference => out.push(3),
        MixedRejection::CompetingCreation(id) => {
            out.push(4);
            entity(out, *id);
        }
    }
    Ok(())
}
fn check_size(size: usize) -> Result<()> {
    if size > MAX_REVISION_BYTES {
        return Err(ShadowReplayError::Parity("projection revision exceeds byte budget"));
    }
    Ok(())
}

// Source summary must be obtained from the same validated immutable inventory
// passed to the full reference replay. No persisted header is trusted.
struct SourceSummary {
    budget: ReplayBudget,
    digest: [u8;32],
    encoded_bytes: usize,
}
impl SourceSummary {
    fn from_facts(scope: Scope, facts: &Facts) -> Result<Self> {
        let mut budget = ReplayBudget::default();
        for op in facts.values() {
            budget.include(scope, op)?;
        }
        let (digest, encoded_bytes) = digest_and_size(scope, facts)?;
        Ok(Self { budget, digest, encoded_bytes })
    }
}
fn encode_revision(scope: Scope, source: SourceSummary, state: &MixedReplay) -> Result<Vec<u8>> {
    let SourceSummary { budget, digest: source_digest, encoded_bytes } = source;
    let (records, values, catalog_edges, mixed_edges, has_catalog) = budget.totals();
    let mut out = Vec::new();
    out.extend_from_slice(FORMAT);
    out.extend_from_slice(&REDUCER_VERSION.to_be_bytes());
    out.extend_from_slice(scope.library.as_bytes());
    out.extend_from_slice(scope.epoch.as_bytes());
    out.extend_from_slice(&source_digest);
    for total in [records, encoded_bytes, values, catalog_edges, mixed_edges] {
        count(&mut out, total);
    }
    out.push(u8::from(has_catalog));
    out.push(u8::from(state.is_complete()));

    count(&mut out, state.accepted().len());
    for id in state.accepted().keys() {
        key(&mut out, *id);
    }
    count(&mut out, state.rejected().len());
    for (id, reason) in state.rejected() {
        key(&mut out, *id);
        rejection(&mut out, reason)?;
        check_size(out.len())?;
    }
    count(&mut out, state.pending().len());
    for (id, missing) in state.pending() {
        key(&mut out, *id);
        keys(&mut out, missing);
        check_size(out.len())?;
    }
    count(&mut out, state.frontier().len());
    for (origin, seq) in state.frontier() {
        out.extend_from_slice(origin.as_bytes());
        out.extend_from_slice(&seq.to_be_bytes());
    }
    match state.collision_report() {
        None => out.push(0),
        Some(report) => {
            out.push(1);
            count(&mut out, report.creations().len());
            for (id, roots) in report.creations() {
                entity(&mut out, *id);
                keys(&mut out, roots);
            }
            keys(&mut out, report.blocked());
        }
    }
    // A checksum helps detect damage but is not a proof of semantics.
    // The verifier compares the entire independently regenerated body.
    check_size(out.len().saturating_add(32))?;
    let checksum = Sha256::digest(&out);
    out.extend_from_slice(&checksum);
    Ok(out)
}

impl ShadowReplay {
    pub(crate) const MAX_PROJECTION_REVISION_BYTES: usize = MAX_REVISION_BYTES;

    /// One-shot status-only build. Consume the checked inventory into the
    /// same full reference reducer instead of retaining a shadow session and
    /// cloning its entire source. No incremental state or RunIndex needed.
    pub(crate) fn build_projection_revision(
        scope: Scope, input: impl IntoIterator<Item = MixedOperation>,
    ) -> Result<Vec<u8>> {
        let facts = collect(scope, input)?;
        let summary = SourceSummary::from_facts(scope, &facts)?;
        let state = replay_mixed(scope, facts.into_values())?;
        encode_revision(scope, summary, &state)
    }

    /// Canonical status-only evidence at this diagnostic session's last
    /// verified snapshot. It may already be stale relative to storage.
    /// No operation payloads, materialized metadata or HistoryView are stored.
    pub fn projection_revision(&self) -> Result<Vec<u8>> {
        let summary = SourceSummary::from_facts(self.scope, &self.evidence)?;
        encode_revision(self.scope, summary, &self.state)
    }

    /// Rejects any non-identical revision, including a forged valid checksum,
    /// wrong scope/version, or same-count source mutation. The returned
    /// session is a fresh full reference replay of the supplied source, never
    /// reconstructed from untrusted revision bytes. Callers must acquire an
    /// independently checked, stable source snapshot before using this API.
    pub fn verify_projection_revision(
        scope: Scope,
        input: impl IntoIterator<Item = MixedOperation>,
        revision: &[u8],
    ) -> Result<Self> {
        check_size(revision.len())?;
        let reference = Self::bootstrap(scope, input)?;
        let expected = reference.projection_revision()?;
        if expected.as_slice() != revision {
            return Err(ShadowReplayError::Parity("projection revision does not match reference"));
        }
        Ok(reference)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{CatalogEvent, CatalogFact, Field, Value},
        history::{Event, Operation, PositionKind, RunKind, TextSpace, OP_SCHEMA},
        mixed_journal::{CatalogEnvelope, CATALOG_ENVELOPE_SCHEMA, encode_mixed},
    };
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn u(n: u128) -> Uuid { Uuid::from_u128(n) }
    fn scope() -> Scope { Scope { library: u(1), epoch: u(2) } }
    fn id(n: u128, seq: u64) -> OpId { OpId { origin: u(n), seq } }
    fn run() -> MixedOperation {
        Operation { scope: scope(), id: id(10, 1), schema: OP_SCHEMA, delivery: BTreeMap::new(),
            event: Event::RunStarted { profile: u(20), run: u(21), kind: RunKind::Initial,
                space: TextSpace { edition: u(22), resource_hash: [1; 32], byte_len: 100 } } }.into()
    }
    fn pos(seq: u64, offset: u64) -> MixedOperation {
        Operation { scope: scope(), id: id(10, seq), schema: OP_SCHEMA, delivery: BTreeMap::new(),
            event: Event::PositionRecorded { run_start: id(10, 1), session: u(23),
                byte_offset: offset, kind: PositionKind::Active, supersedes: None } }.into()
    }
    fn create(origin: u128) -> MixedOperation {
        MixedOperation::Catalog(CatalogEnvelope { schema: CATALOG_ENVELOPE_SCHEMA,
            fact: CatalogFact { scope: scope(), id: id(origin, 1), event: CatalogEvent::Create {
                entity: EntityId { kind: EntityKind::Work, id: u(30) }, parent: None,
                fields: BTreeMap::from([(Field::Title, Value::Text("book".into()))]),
            } }, delivery: BTreeMap::new() })
    }



    #[test]
    fn one_shot_revision_preserves_exact_session_bytes_and_admission() {
        for facts in [
            vec![],
            vec![run(), pos(2, 10), create(40)],
            vec![run(), pos(2, 101), pos(3, 10), create(40), create(41)],
            vec![pos(3, 10)],
        ] {
            let session = ShadowReplay::bootstrap(scope(), facts.clone()).unwrap();
            let expected = session.projection_revision().unwrap();
            assert_eq!(ShadowReplay::build_projection_revision(scope(), facts.clone()).unwrap(), expected);
            let mut reordered = facts;
            reordered.reverse();
            if let Some(first) = reordered.first().cloned() {
                reordered.push(first);
            }
            assert_eq!(ShadowReplay::build_projection_revision(scope(), reordered).unwrap(), expected);
        }
        let conflicting = vec![run(), pos(2, 10), pos(2, 11)];
        assert_eq!(
            ShadowReplay::build_projection_revision(scope(), conflicting.clone()).unwrap_err(),
            ShadowReplay::bootstrap(scope(), conflicting).err().unwrap(),
        );
        let other = Scope { library: u(99), epoch: u(2) };
        assert!(ShadowReplay::build_projection_revision(other, [run()]).is_err());
    }

    #[test]
    fn v1_header_matches_independent_canonical_source_inventory() {
        for facts in [vec![], vec![run(), pos(2, 101), pos(3, 10), create(40), create(41)]] {
            let shadow = ShadowReplay::bootstrap(scope(), facts).unwrap();
            let revision = shadow.projection_revision().unwrap();
            let mut h = Sha256::new();
            h.update(b"HomeLibrary/derived-index/v1");
            h.update(scope().library.as_bytes());
            h.update(scope().epoch.as_bytes());
            let mut total = 0u64;
            for (id, op) in &shadow.evidence {
                let bytes = encode_mixed(op).unwrap();
                total += bytes.len() as u64;
                h.update(id.origin.as_bytes());
                h.update(id.seq.to_be_bytes());
                h.update((bytes.len() as u32).to_be_bytes());
                h.update(Sha256::digest(&bytes));
            }
            let digest_offset = FORMAT.len() + 4 + 32;
            let expected: [u8;32] = h.finalize().into();
            assert_eq!(&revision[digest_offset..digest_offset+32], &expected);
            let size_offset = digest_offset + 32 + 8;
            assert_eq!(&revision[size_offset..size_offset+8], &total.to_be_bytes());
            assert_eq!(&revision[..FORMAT.len()], FORMAT);
        }
    }

    #[test]
    fn exact_status_revision_is_order_independent_and_rejects_stale_source() {
        let facts = vec![run(), pos(2, 101), pos(3, 10), create(40), create(41)];
        let shadow = ShadowReplay::bootstrap(scope(), facts.clone()).unwrap();
        assert_eq!(shadow.state().accepted().len(), 1);
        assert_eq!(shadow.state().pending().len(), 1);
        assert_eq!(shadow.state().rejected().len(), 3);
        assert!(shadow.state().collision_report().is_some());
        let revision = shadow.projection_revision().unwrap();
        let mut reordered = facts.clone();
        reordered.reverse();
        reordered.push(run());
        let verified = ShadowReplay::verify_projection_revision(scope(), reordered, &revision).unwrap();
        assert_eq!(verified.state(), shadow.state());
        let mut changed = facts.clone();
        changed[1] = pos(2, 102); // Same count and same rejection reason.
        assert!(ShadowReplay::verify_projection_revision(scope(), changed, &revision).is_err());
        assert!(ShadowReplay::verify_projection_revision(scope(), facts[..4].iter().cloned(), &revision).is_err());
    }

    #[test]
    fn revision_is_not_a_checksum_only_proof_and_binds_empty_scope() {
        let facts = vec![run(), pos(2, 10)];
        let revision = ShadowReplay::bootstrap(scope(), facts.clone()).unwrap().projection_revision().unwrap();
        let mut forged = revision.clone();
        let body = forged.len() - 32;
        // Change the final collision tag, then recompute a valid checksum.
        forged[body - 1] ^= 1;
        let checksum = Sha256::digest(&forged[..body]);
        forged[body..].copy_from_slice(&checksum);
        assert!(ShadowReplay::verify_projection_revision(scope(), facts.clone(), &forged).is_err());
        assert!(ShadowReplay::verify_projection_revision(scope(), facts, &revision[..revision.len()-1]).is_err());
        let empty = ShadowReplay::bootstrap(scope(), []).unwrap().projection_revision().unwrap();
        let other = Scope { library: u(3), epoch: u(2) };
        assert!(ShadowReplay::verify_projection_revision(other, [], &empty).is_err());
        assert!(ShadowReplay::verify_projection_revision(scope(), [], &empty).is_ok());
    }
}
