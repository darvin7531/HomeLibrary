use super::{RuntimeHandle, Ticket, queue::{Lane, Work}};
use crate::{BackupReport, Book, BookCursor, BookPage, Checkpoint, DurableJob, DurableJobPage, Identity, ImportStatus, RecoveryPage, RecoveryReport, Result, Verification};
use std::path::Path;
use crate::history::{TextSpace,Scope,JournalScope,JournalReceipt,Replay,LocalHistoryCommand,Operation,DraftWrite,ProgressDraft,FreezeDraft,ProducerClaim,ProducerLease,check_batch};

impl RuntimeHandle {
    pub fn start_txt_pass(&self,edition:uuid::Uuid,opened_offset:i64,expected_revision:i64,repeat:bool)->Result<Ticket<crate::activity::TxtActivity>>{
        self.submit(Lane::Control,move|lib|lib.start_txt_pass(edition,opened_offset,expected_revision,repeat))
    }
    pub fn start_document_pass(&self,edition:uuid::Uuid,source_hash:[u8;32],space:crate::activity::DocumentSpace,opened_offset:u64,expected_revision:u64,repeat:bool)->Result<Ticket<crate::activity::DocumentActivity>>{
        self.submit(Lane::Control,move|lib|lib.start_document_pass(edition,source_hash,space,opened_offset,expected_revision,repeat))
    }

    pub fn start_document_activity(&self,edition:uuid::Uuid,source_hash:[u8;32],space:crate::activity::DocumentSpace,opened_offset:u64,expected_revision:u64)->Result<Ticket<crate::activity::DocumentActivity>>{
        self.submit(Lane::Control,move|lib|lib.start_document_activity(edition,source_hash,space,opened_offset,expected_revision))
    }
    pub fn record_document_activity(&self,id:uuid::Uuid,sample:crate::activity::ActivitySample)->Result<Ticket<crate::activity::DocumentActivity>>{
        sample.check()?;self.submit(Lane::Control,move|lib|lib.record_document_activity(id,sample))
    }
    pub fn document_activity_page(&self,after:Option<crate::activity::ActivityCursor>,limit:usize)->Result<Ticket<crate::activity::DocumentActivityPage>>{
        self.submit(Lane::Control,move|lib|lib.document_activity_page(after,limit))
    }

    pub fn start_audio_activity(&self,edition:uuid::Uuid,group:Option<uuid::Uuid>,position_ms:u64,duration_ms:u64)->Result<Ticket<crate::activity::AudioActivity>>{
        self.submit(Lane::Control,move|lib|lib.start_audio_activity(edition,group,position_ms,duration_ms))
    }
    pub fn record_audio_activity(&self,id:uuid::Uuid,expected_revision:u64,interval:crate::activity::PlayedInterval)->Result<Ticket<crate::activity::AudioActivity>>{
        interval.check()?;
        self.submit(Lane::Control,move|lib|lib.record_audio_activity(id,expected_revision,interval))
    }
    pub fn audio_activity_page(&self,after:Option<crate::activity::ActivityCursor>,limit:usize)->Result<Ticket<crate::activity::AudioActivityPage>>{
        self.submit(Lane::Control,move|lib|lib.audio_activity_page(after,limit))
    }

    pub fn start_txt_activity(&self,edition:uuid::Uuid,opened_offset:i64,expected_revision:i64)->Result<Ticket<crate::activity::TxtActivity>>{
        self.submit(Lane::Control,move|lib|lib.start_txt_activity(edition,opened_offset,expected_revision))
    }
    pub fn record_txt_activity(&self,id:uuid::Uuid,sample:crate::activity::ActivitySample)->Result<Ticket<crate::activity::TxtActivity>>{
        sample.check()?;
        self.submit(Lane::Control,move|lib|lib.record_txt_activity(id,sample))
    }
    pub fn txt_activity_page(&self,after:Option<crate::activity::ActivityCursor>,limit:usize)->Result<Ticket<crate::activity::ActivityPage>>{
        self.submit(Lane::Control,move|lib|lib.txt_activity_page(after,limit))
    }

    pub fn local_history_page(&self,scope:Scope,after:Option<crate::history::OpId>,limit:usize)->Result<Ticket<crate::LocalHistoryPage>>{
        self.submit(Lane::Bulk,move|lib|lib.local_history_page(scope,after,limit))
    }

    pub fn replay_archive_checkpoint(&self,plan:crate::mixed_journal::ArchiveCheckpointPlan)
        ->Result<Ticket<crate::mixed_journal::ArchiveCheckpointReplay>>{
        plan.frontier()?;
        self.submit(Lane::Bulk,move |lib|lib.replay_archive_checkpoint(plan))
    }

    pub fn publish_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)
        ->Result<Ticket<crate::mixed_journal::ArchiveSegmentManifest>>{
        range.record_count().map_err(|e|crate::Error::Invalid(e.to_string()))?;
        self.submit(Lane::Bulk,move |lib|lib.publish_archive_segment(range))
    }
    pub fn check_published_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)
        ->Result<Ticket<crate::mixed_journal::ArchiveSegmentManifest>>{
        range.record_count().map_err(|e|crate::Error::Invalid(e.to_string()))?;
        self.submit(Lane::Bulk,move |lib|lib.check_published_archive_segment(range))
    }

    pub fn build_archive_segment(&self,range:crate::mixed_journal::ArchiveRange)->Result<Ticket<Vec<u8>>>{
        range.record_count().map_err(|e|crate::Error::Invalid(e.to_string()))?;
        self.submit(Lane::Bulk,move |lib|lib.build_archive_segment(range))
    }
    pub fn verify_archive_segment(&self,range:crate::mixed_journal::ArchiveRange,encoded:Vec<u8>)
        ->Result<Ticket<crate::mixed_journal::ArchiveSegmentManifest>>{
        range.record_count().map_err(|e|crate::Error::Invalid(e.to_string()))?;
        if encoded.len()>crate::mixed_journal::MAX_ARCHIVE_SEGMENT_BYTES{
            return Err(crate::Error::Invalid("archive segment capacity exceeded".into()));
        }
        self.submit(Lane::Bulk,move |lib|lib.verify_archive_segment(range,&encoded))
    }

    pub fn analyze_retention_cut(&self,cut:crate::mixed_journal::RetentionCut)
        ->Result<Ticket<crate::mixed_journal::RetentionCutReport>>{
        cut.validate()?;
        self.submit(Lane::Bulk,move |lib|lib.analyze_retention_cut(cut))
    }
 
    pub fn retention_inventory(&self)->Result<Ticket<crate::mixed_journal::RetentionInventory>>{
        self.submit(Lane::Bulk,|lib|lib.retention_inventory())
    }

    pub fn init_history(&self)->Result<Ticket<Scope>>{
        self.submit(Lane::Control,|lib|lib.init_history())
    }
    pub fn history_scopes(&self)->Result<Ticket<Vec<JournalScope>>>{
        self.submit(Lane::Control,|lib|lib.history_scopes())
    }
    pub fn history_store(&self,scope:Scope,records:Vec<Vec<u8>>)->Result<Ticket<JournalReceipt>>{
        check_batch(&records)?;
        self.submit(Lane::Bulk,move |lib|lib.history_store(scope,&records))
    }
    pub fn mixed_store(&self,scope:Scope,records:Vec<Vec<u8>>)->Result<Ticket<JournalReceipt>>{
        crate::mixed_journal::check_mixed_batch(&records)?;
        self.submit(Lane::Bulk,move |lib|lib.mixed_store(scope,&records))
    }
    pub fn history_append(&self,scope:Scope,request:uuid::Uuid,command:LocalHistoryCommand)->Result<Ticket<Operation>>{
        if request.is_nil(){return Err(crate::Error::Invalid("nil local history request".into()));}
        command.intended(scope)?;
        self.submit(Lane::Bulk,move |lib|lib.history_append(scope,request,&command))
    }
    pub fn catalog_append(&self,scope:Scope,request:uuid::Uuid,command:crate::catalog::LocalCatalogCommand)
        ->Result<Ticket<crate::mixed_journal::CatalogEnvelope>>{
        if request.is_nil(){return Err(crate::Error::Invalid("nil local catalog request".into()));}
        crate::catalog::catalog_command_digest(scope,&command)
            .map_err(|e|crate::Error::Invalid(format!("catalog command: {e}")))?;
        self.submit(Lane::Bulk,move |lib|lib.catalog_append(scope,request,&command))
    }
    pub fn save_history_checkpoint(&self,write:DraftWrite)->Result<Ticket<ProgressDraft>>{
        self.submit(Lane::Control,move |lib|lib.save_history_checkpoint(&write))
    }
    pub fn freeze_history_draft(&self,freeze:FreezeDraft)->Result<Ticket<Operation>>{
        freeze.event()?;
        self.submit(Lane::Bulk,move |lib|lib.freeze_history_draft(&freeze))
    }
    pub fn claim_history_producer(&self,claim:ProducerClaim)->Result<Ticket<ProducerLease>>{
        self.submit(Lane::Control,move |lib|lib.claim_history_producer(&claim))
    }
    pub fn history_producer(&self,scope:Scope,edition:uuid::Uuid)->Result<Ticket<Option<ProducerLease>>>{
        self.submit(Lane::Control,move |lib|lib.history_producer(scope,edition))
    }
    pub fn save_fenced_checkpoint(&self,lease:ProducerLease,write:DraftWrite)->Result<Ticket<ProgressDraft>>{
        self.submit(Lane::Control,move |lib|lib.save_fenced_checkpoint(&lease,&write))
    }
    pub fn freeze_fenced_draft(&self,lease:ProducerLease,freeze:FreezeDraft)->Result<Ticket<Operation>>{
        freeze.event()?;
        self.submit(Lane::Bulk,move |lib|lib.freeze_fenced_draft(&lease,&freeze))
    }
    pub fn history_draft(&self,scope:Scope,edition:uuid::Uuid)->Result<Ticket<Option<ProgressDraft>>>{
        self.submit(Lane::Control,move |lib|lib.history_draft(scope,edition))
    }
    pub fn history_records(&self,scope:Scope)->Result<Ticket<Vec<Vec<u8>>>>{
        self.submit(Lane::Bulk,move |lib|lib.history_records(scope))
    }
    pub fn history_replay(&self,scope:Scope)->Result<Ticket<Replay>>{
        self.submit(Lane::Bulk,move |lib|lib.history_replay(scope))
    }
    pub fn publish_txt_catalog(&self,scope:Scope,space:TextSpace,work_request:uuid::Uuid,edition_request:uuid::Uuid)
        ->Result<Ticket<crate::mixed_journal::TxtCatalogLink>>{
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::Publish{
            scope,space,work_request,edition_request,reply})))?;
        Ok(ticket)
    }
    pub fn txt_catalog_link(&self,scope:Scope,edition:uuid::Uuid)->Result<Ticket<Option<crate::mixed_journal::TxtCatalogLink>>>{
        self.submit(Lane::Bulk,move |lib|lib.txt_catalog_link(scope,edition))
    }
    pub fn read_catalog_txt(&self,scope:Scope,edition:uuid::Uuid)->Result<Ticket<String>>{
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::Read{scope,edition,reply})))?;
        Ok(ticket)
    }
    pub fn start_catalog_run(&self,scope:Scope,request:uuid::Uuid,space:TextSpace,run:uuid::Uuid,kind:crate::history::RunKind)
        ->Result<Ticket<Operation>>{
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::Start{scope,request,space,run,kind,reply})))?;
        Ok(ticket)
    }
    pub fn catalog_reading_state(&self,scope:Scope,edition:uuid::Uuid,run_start:crate::history::OpId)
        ->Result<Ticket<crate::mixed_journal::CatalogReadingState>>{
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::Resume{scope,edition,run_start,reply})))?;
        Ok(ticket)
    }
    pub fn catalog_shared_reading_state(&self,scope:Scope,edition:uuid::Uuid,anchor:crate::history::OpId)
        ->Result<Ticket<crate::mixed_journal::CatalogSharedReadingState>>{
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::SharedResume{scope,edition,anchor,reply})))?;
        Ok(ticket)
    }
    pub fn choose_catalog_shared_resume(&self,command:crate::mixed_journal::CatalogSharedChoice)
        ->Result<Ticket<Operation>>{
        command.validate()?;
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::VerifiedTxt(Box::new(super::io::TxtRequest::SharedChoose{command,reply})))?;
        Ok(ticket)
    }
    pub fn recovery_preview(&self,source:Scope)->Result<Ticket<crate::mixed_journal::RecoveryPreview>>{
        self.submit(Lane::Bulk,move |lib|lib.recovery_preview(source))
    }
    pub fn recover_catalog(&self,plan:crate::mixed_journal::RecoveryPlan)
        ->Result<Ticket<Vec<crate::mixed_journal::CatalogEnvelope>>>{
        crate::mixed_journal::recovery_plan_digest(&plan)
            .map_err(|e|crate::Error::Invalid(format!("recovery plan: {e}")))?;
        self.submit(Lane::Bulk,move |lib|lib.recover_catalog(&plan))
    }
    pub fn rebuild_journal_index(&self,scope:Scope)->Result<Ticket<crate::mixed_journal::JournalIndexReport>>{
        self.submit(Lane::Bulk,move |lib|lib.rebuild_journal_index(scope))
    }
    pub fn update_journal_index(&self,scope:Scope)->Result<Ticket<crate::mixed_journal::JournalIndexUpdate>>{
        self.submit(Lane::Bulk,move |lib|lib.update_journal_index(scope))
    }
    pub fn verify_journal_index(&self,scope:Scope)->Result<Ticket<crate::mixed_journal::JournalIndexReport>>{
        self.submit(Lane::Bulk,move |lib|lib.verify_journal_index(scope))
    }
    pub fn mixed_records(&self,scope:Scope)->Result<Ticket<Vec<Vec<u8>>>>{
        self.submit(Lane::Bulk,move |lib|lib.mixed_records(scope))
    }
    pub fn mixed_replay(&self,scope:Scope)->Result<Ticket<crate::mixed_journal::MixedReplay>>{
        self.submit(Lane::Bulk,move |lib|lib.mixed_replay(scope))
    }
    pub fn identity(&self) -> Result<Ticket<Identity>> {
        self.submit(Lane::Control, |lib| lib.identity())
    }
    pub fn list(&self) -> Result<Ticket<Vec<Book>>> {
        self.submit(Lane::Control, |lib| lib.list())
    }
    pub fn list_page(&self, after: Option<BookCursor>, limit: usize) -> Result<Ticket<BookPage>> {
        self.submit(Lane::Control,move |lib| lib.list_page(after.as_ref(),limit))
    }
    pub fn resume(&self, id: impl Into<String>) -> Result<Ticket<Checkpoint>> {
        let id = id.into();
        self.submit(Lane::Control, move |lib| lib.resume(&id))
    }
    pub fn save_checkpoint(&self, id: impl Into<String>, offset: i64, expected_revision: i64) -> Result<Ticket<Checkpoint>> {
        let id = id.into();
        self.submit(Lane::Control, move |lib| lib.save_checkpoint(&id, offset, expected_revision))
    }
    pub fn import_status(&self) -> Result<Ticket<Vec<ImportStatus>>> {
        self.submit(Lane::Control, |lib| lib.import_status())
    }
    pub fn recovery_page(&self, after: i64, limit: usize) -> Result<Ticket<RecoveryPage>> {
        self.submit(Lane::Control, move |lib| lib.recovery_page(after, limit))
    }
    pub fn startup_recovery(&self) -> Result<Ticket<RecoveryReport>> {
        self.submit(Lane::Control, |lib| Ok(lib.startup_recovery()))
    }
    pub fn enqueue_import(&self,id:impl Into<String>,title:impl Into<String>) -> Result<Ticket<DurableJob>> {
        let (id,title)=(id.into(),title.into());
        self.submit(Lane::Control,move |lib| lib.enqueue_import(&id,&title))
    }
    pub fn durable_job(&self,id:impl Into<String>) -> Result<Ticket<DurableJob>> {
        let id=id.into();
        self.submit(Lane::Control,move |lib| lib.durable_job(&id))
    }
    pub fn durable_jobs(&self,after:impl Into<String>,limit:usize) -> Result<Ticket<DurableJobPage>> {
        let after=after.into();
        self.submit(Lane::Control,move |lib| lib.durable_jobs(&after,limit))
    }
    pub fn execute_queued_import(&self,id:impl Into<String>,path:impl AsRef<Path>) -> Result<Ticket<Book>> {
        let path=std::path::absolute(path.as_ref())?;
        let (ticket,reply)=super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk,Work::ExecuteQueuedImport(id.into(),path,reply))?;
        Ok(ticket)
    }
    // Serialize cancellation with execution, not with unrelated control reads.
    pub fn cancel_queued_import(&self,id:impl Into<String>) -> Result<Ticket<DurableJob>> {
        let id=id.into();
        self.submit(Lane::Bulk,move |lib| lib.cancel_queued_import(&id))
    }
    pub fn retry_import(&self, id: impl Into<String>) -> Result<Ticket<Book>> {
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::RetryImport(id.into(), reply))?;
        Ok(ticket)
    }
    pub fn import_txt(&self, path: impl AsRef<Path>) -> Result<Ticket<Book>> {
        let path = std::path::absolute(path.as_ref())?;
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_import(super::io::ImportRequest { path, reply })?;
        Ok(ticket)
    }
    pub fn read_text(&self, id: impl Into<String>) -> Result<Ticket<String>> {
        let id = id.into();
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Read(id, reply))?;
        Ok(ticket)
    }
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<Ticket<BackupReport>> {
        let path = std::path::absolute(destination.as_ref())?;
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Backup(path, reply))?;
        Ok(ticket)
    }
    pub fn verify(&self) -> Result<Ticket<Vec<Verification>>> {
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Verify(reply))?;
        Ok(ticket)
    }
}
