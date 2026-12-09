use super::Library;
use crate::{Result,history::*,mixed_journal::MixedReplay};

impl Library {
    /// Reference-checked replay of a sealed historical prefix and SQL tail.
    /// This does not relocate or delete canonical evidence.
    pub fn replay_archive_checkpoint(&self,plan:crate::mixed_journal::ArchiveCheckpointPlan)
        ->Result<crate::mixed_journal::ArchiveCheckpointReplay>{
        self.db.replay_archive_checkpoint(plan,&self.root)
    }

    /// Publish a sealed diagnostic copy of this exact canonical range.
    /// No source removal; existing mismatching files are never replaced.
    pub fn publish_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)
        ->Result<crate::mixed_journal::ArchiveSegmentManifest>{
        self.db.publish_archive_segment(range,&self.root,self.disk_policy)
    }
    /// Recheck a published copy against the current authoritative source.
    pub fn check_published_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)
        ->Result<crate::mixed_journal::ArchiveSegmentManifest>{
        self.db.check_published_archive_segment(range,&self.root)
    }

    /// Export one bounded canonical range without moving any source rows.
    pub fn build_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)->Result<Vec<u8>>{
        self.db.build_archive_segment(range)
    }
    /// Exact comparison to checked original canonical bytes, not just
    /// internally consistent segment checksums.
    pub fn verify_archive_segment(&self,range:crate::mixed_journal::ArchiveRange,encoded:&[u8])
        ->Result<crate::mixed_journal::ArchiveSegmentManifest>{
        self.db.verify_archive_segment(range,encoded)
    }

    /// Analyze an explicit inclusive per-origin cut. Never removes facts
    /// or authorizes compaction, even for a closed accepted prefix.
    pub fn analyze_retention_cut(&self,cut:crate::mixed_journal::RetentionCut)
        ->Result<crate::mixed_journal::RetentionCutReport>{
        self.db.analyze_retention_cut(cut)
    }

    /// Checked resource inventory across all retained scopes, including
    /// archives. No compaction authority or semantic acceptance claim.
    pub fn retention_inventory(&self)->Result<crate::mixed_journal::RetentionInventory>{
        self.db.retention_inventory()
    }

    /// Explicit local initialization; not a membership or pairing operation.
    pub fn init_history(&mut self)->Result<Scope>{self.db.init_history()}
    pub fn history_scopes(&self)->Result<Vec<JournalScope>>{self.db.history_scopes()}

    /// Store envelope-valid canonical records atomically. Pending and
    /// semantically rejected facts remain evidence; receipt is NOT an ACK.
    pub fn history_store(&mut self,scope:Scope,records:&[Vec<u8>])->Result<JournalReceipt>{
        self.db.history_store(scope,records)
    }

    /// Store canonical mixed records as durable local evidence only.
    /// No peer authentication, authorization, semantic ACK or network API.
    /// Pending/rejected facts and projection errors are not acceptance.
    pub fn mixed_store(&mut self,scope:Scope,records:&[Vec<u8>])->Result<JournalReceipt>{
        self.db.mixed_store(scope,records)
    }

    /// Allocate the local origin's next sequence and commit the immutable
    /// operation plus request receipt in one transaction. Retry with same ID.
    pub fn history_append(&mut self,scope:Scope,request:uuid::Uuid,command:&LocalHistoryCommand)->Result<Operation>{
        self.db.history_append(scope,request,command)
    }

    /// Author a local catalog fact and its full-intent receipt atomically.
    /// Does not mutate the legacy TXT catalog or remove asset bytes.
    pub fn catalog_append(&mut self,scope:Scope,request:uuid::Uuid,command:&crate::catalog::LocalCatalogCommand)
        ->Result<crate::mixed_journal::CatalogEnvelope>{self.db.catalog_append(scope,request,command)}

    /// Review raw creation seeds in a restored archived scope. These are
    /// historical evidence, not current or accepted metadata.
    pub fn recovery_preview(&self,source:Scope)->Result<crate::mixed_journal::RecoveryPreview>{
        self.db.recovery_preview(source)
    }
    /// Explicit one-shot metadata recovery into a new empty local scope.
    pub fn recover_catalog(&mut self,plan:&crate::mixed_journal::RecoveryPlan)
        ->Result<Vec<crate::mixed_journal::CatalogEnvelope>>{self.db.recover_catalog(plan)}

    /// Atomically save a verified local TXT checkpoint and unpublished draft.
    pub fn save_history_checkpoint(&mut self,write:&DraftWrite)->Result<ProgressDraft>{
        let id=write.edition.to_string();
        let book=self.db.get(&id)?;
        self.checkpoint_cache.validate(&self.cas,&book,write.byte_offset)?;
        self.db.save_history_checkpoint(write,&book,None)
    }

    /// Atomically publish the exact draft version and retain a durable receipt.
    /// No reading coverage is inferred from a checkpoint.
    pub fn freeze_history_draft(&mut self,freeze:&FreezeDraft)->Result<Operation>{
        self.db.freeze_history_draft(freeze,None)
    }

    /// Rotate a local producer fence via compare-and-swap. A coordinator
    /// must explicitly claim again after recreating a producer.
    pub fn claim_history_producer(&mut self,claim:&ProducerClaim)->Result<ProducerLease>{
        self.db.claim_history_producer(claim)
    }

    pub fn history_producer(&self,scope:Scope,edition:uuid::Uuid)->Result<Option<ProducerLease>>{
        self.db.history_producer(scope,edition)
    }

    pub fn save_fenced_checkpoint(&mut self,lease:&ProducerLease,write:&DraftWrite)->Result<ProgressDraft>{
        let book=self.db.get(&write.edition.to_string())?;
        self.checkpoint_cache.validate(&self.cas,&book,write.byte_offset)?;
        self.db.save_history_checkpoint(write,&book,Some(lease))
    }

    pub fn freeze_fenced_draft(&mut self,lease:&ProducerLease,freeze:&FreezeDraft)->Result<Operation>{
        self.db.freeze_history_draft(freeze,Some(lease))
    }

    /// Read the last unpublished position in an active or archived scope.
    pub fn history_draft(&self,scope:Scope,edition:uuid::Uuid)->Result<Option<ProgressDraft>>{
        self.db.history_draft(scope,edition)
    }

    /// Legacy-only scope API: reject mixed scopes rather than filtering
    /// sequence predecessors. Includes archived read-only scopes.
    pub fn history_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{self.db.history_records(scope)}
    pub fn history_replay(&self,scope:Scope)->Result<Replay>{self.db.history_replay(scope)}
    /// Build a disposable on-disk diagnostic index from canonical evidence.
    /// No admission, authoring, reading or backup relies on this index.
    pub fn rebuild_journal_index(&self,scope:Scope)->Result<crate::mixed_journal::JournalIndexReport>{
        self.db.rebuild_journal_index(scope,&self.root,self.disk_policy)
    }
    /// Extend a verified append-only subset, without rewriting old fact/edge rows.
    /// Full source validation remains mandatory; no current-state authority.
    pub fn update_journal_index(&self,scope:Scope)->Result<crate::mixed_journal::JournalIndexUpdate>{
        self.db.update_journal_index(scope,&self.root,self.disk_policy)
    }
    /// Full reference verification of the currently indexed scope.
    pub fn verify_journal_index(&self,scope:Scope)->Result<crate::mixed_journal::JournalIndexReport>{
        self.db.verify_journal_index(scope,&self.root)
    }

    /// Diagnostic session over one verified immutable source snapshot.
    /// Never used for current reads, authoring, admission or ACK.
    pub fn begin_shadow_replay(&self,scope:Scope)->Result<crate::mixed_journal::ShadowReplay>{
        self.db.begin_shadow_replay(scope)
    }
    /// Compare incremental status evaluation with full reference replay and
    /// the independently verified sidecar update. Session changes only on parity.
    pub fn refresh_shadow_replay(&self,shadow:&mut crate::mixed_journal::ShadowReplay,
        index:&crate::mixed_journal::JournalIndexUpdate)->Result<crate::mixed_journal::ShadowReplayUpdate>{
        self.db.refresh_shadow_replay(shadow,index)
    }

    /// Explicit diagnostic rebuild. Replaces one disposable root-wide
    /// revision; requesting a different scope does not retain both copies.
    /// No current reads, authoring, admission, backups or ACK depend on it.
    pub fn rebuild_projection_revision(&self, scope: Scope) -> Result<u64> {
        self.db.rebuild_projection_revision(scope, &self.root, self.disk_policy)
    }

    /// Integrity-only diagnostic: regenerate the exact revision with a full
    /// reference replay, compare the file, and return its verified byte size.
    /// No retained session, automatic repair, acceptance, or current-state
    /// authority. Success does not imply the source is semantically complete.
    pub fn check_projection_revision(&self, scope: Scope) -> Result<u64> {
        self.db.check_projection_revision(scope, &self.root)
    }

    /// Verify every byte against a fresh replay of the actual checked source.
    /// Missing, stale, invalid or corrupt revision is an error. For explicit
    /// diagnostic fallback use begin_shadow_replay(scope), then optionally
    /// rebuild. There is no fast cold start or automatic recovery on open.
    pub fn verify_projection_revision(&self, scope: Scope) -> Result<crate::mixed_journal::ShadowReplay> {
        self.db.verify_projection_revision(scope, &self.root)
    }

    /// Full immutable records, including catalog and archived evidence.
    /// No trust admission or durable ACK.
    pub fn mixed_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{self.db.mixed_records(scope)}
    pub fn mixed_replay(&self,scope:Scope)->Result<MixedReplay>{self.db.mixed_replay(scope)}
}
