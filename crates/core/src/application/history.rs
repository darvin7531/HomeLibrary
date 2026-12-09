use super::Library;
use crate::{Result,history::*,mixed_journal::MixedReplay};

impl Library {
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

    /// Explicitly publish an already imported immutable TXT asset. The
    /// caller supplies exact coordinates and two stable request IDs.
    pub fn publish_txt_catalog(&mut self,scope:Scope,space:&TextSpace,work_request:uuid::Uuid,
        edition_request:uuid::Uuid)->Result<crate::mixed_journal::TxtCatalogLink>{
        let book=self.db.get(&space.edition.to_string())?;
        // Do not publish a declaration merely because SQL has a hash.
        self.cas.read_text(&book.hash,book.bytes)?;
        self.db.publish_txt_catalog(scope,space,work_request,edition_request)
    }
    /// Immutable local association, including archived/hidden evidence.
    pub fn txt_catalog_link(&self,scope:Scope,edition:uuid::Uuid)
        ->Result<Option<crate::mixed_journal::TxtCatalogLink>>{self.db.txt_catalog_link(scope,edition)}
    /// Current catalog reading path. Never fall back to a legacy title or
    /// a stale/deleted/conflicted entity. Verify bytes on every read.
    pub fn read_catalog_txt(&self,scope:Scope,edition:uuid::Uuid)->Result<String>{
        let link=self.db.visible_txt_link(scope,edition)?;
        let book=self.db.get(&link.space.edition.to_string())?;
        self.cas.read_text(&book.hash,book.bytes)
    }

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
    /// Full immutable records, including catalog and archived evidence.
    /// No trust admission or durable ACK.
    pub fn mixed_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{self.db.mixed_records(scope)}
    pub fn mixed_replay(&self,scope:Scope)->Result<MixedReplay>{self.db.mixed_replay(scope)}
}
