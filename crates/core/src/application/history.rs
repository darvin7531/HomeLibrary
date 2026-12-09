use super::Library;
use crate::{Error,Result,history::*};

impl Library {
    /// Explicit local initialization; not a membership or pairing operation.
    pub fn init_history(&mut self)->Result<Scope>{self.db.init_history()}
    pub fn history_scopes(&self)->Result<Vec<JournalScope>>{self.db.history_scopes()}

    /// Store envelope-valid canonical records atomically. Pending and
    /// semantically rejected facts remain evidence; receipt is NOT an ACK.
    pub fn history_store(&mut self,scope:Scope,records:&[Vec<u8>])->Result<JournalReceipt>{
        self.db.history_store(scope,records)
    }

    /// Allocate the local origin's next sequence and commit the immutable
    /// operation plus request receipt in one transaction. Retry with same ID.
    pub fn history_append(&mut self,scope:Scope,request:uuid::Uuid,command:&LocalHistoryCommand)->Result<Operation>{
        self.db.history_append(scope,request,command)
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

    /// Includes archived read-only scope records after isolated restore.
    pub fn history_records(&self,scope:Scope)->Result<Vec<Vec<u8>>>{self.db.history_records(scope)}

    /// Rebuild the experimental projection from durable bytes. No local
    /// checkpoint mutation or persistent accepted frontier.
    pub fn history_replay(&self,scope:Scope)->Result<Replay>{
        let records=self.history_records(scope)?;
        let ops=records.iter().map(|r|decode_operation(scope,r)
            .map_err(|e|Error::Integrity(format!("stored history: {e}")))).collect::<Result<Vec<_>>>()?;
        replay(scope,ops).map_err(|e|Error::Integrity(format!("history replay: {e}")))
    }
}
