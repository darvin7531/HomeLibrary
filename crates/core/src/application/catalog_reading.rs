//! Current local catalog reading, distinct from legacy inventory and raw
//! history evidence. The file worker verifies immutable bytes, then the
//! owner checks the current link and scope again before returning/committing.
use super::Library;
use crate::{Book,Error,Result,history::*,mixed_journal::{TxtCatalogLink,CatalogReadingState,CatalogSharedReadingState,CatalogSharedChoice,MixedOperation,MixedReplay}};
use uuid::Uuid;
use crate::storage::sqlite::ReadStamp;

fn exact(book:&Book,space:&TextSpace)->Result<()>{
    let hash=space.resource_hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
    if book.edition_id!=space.edition.to_string()||book.hash!=hash||u64::try_from(book.bytes).ok()!=Some(space.byte_len){
        return Err(Error::Invalid("TXT coordinate does not match physical asset".into()));
    }
    Ok(())
}
fn same(prepared:&Book,current:&Book)->Result<()>{
    if prepared!=current{return Err(Error::Integrity("physical TXT changed during verification".into()));}
    Ok(())
}
fn boundary(text:&str,offset:u64)->Result<()>{
    if !usize::try_from(offset).ok().is_some_and(|offset|text.is_char_boundary(offset)){
        return Err(Error::Invalid("history coordinate is not a verified UTF-8 boundary".into()));
    }
    Ok(())
}
fn run_matches(state:&MixedReplay,run:OpId,space:&TextSpace,profile:Uuid)->Result<()>{
    if !matches!(state.accepted().get(&run),Some(MixedOperation::History(Operation{
        event:Event::RunStarted{profile:p,space:s,..},..})) if *p==profile&&s==space){
        return Err(Error::Invalid("run does not match current local TXT edition/profile".into()));
    }
    Ok(())
}


// Bounded, one-request observation. No full mixed projection or journal
// survives the file phase. Never used as evidence for remote admission.
pub(crate) struct PreparedCatalogRead{
    pub(crate) book:Book,
    link:TxtCatalogLink,
    stamp:ReadStamp,
    resume:Option<PreparedResume>,
}
struct PreparedResume{
    history:HistoryView,
    draft:Option<ProgressDraft>,
    // Original accepted endpoints, including superseded evidence. Each
    // operation contributes at most two; bounded by MAX_JOURNAL_RECORDS.
    offsets:Vec<u64>,
}

fn prepare_resume(state:&MixedReplay,link:&TxtCatalogLink,profile:Uuid,run_start:OpId,
    draft:Option<ProgressDraft>)->Result<PreparedResume>{
    run_matches(state,run_start,&link.space,profile)?;
    let mut offsets=Vec::new();
    for op in state.accepted().values(){
        if let MixedOperation::History(op)=op{
            match &op.event{
                Event::PositionRecorded{run_start:r,byte_offset,..} if *r==run_start=>offsets.push(*byte_offset),
                Event::TraversalRecorded{run_start:r,interval,..} if *r==run_start=>{
                    offsets.push(interval.start);offsets.push(interval.end);
                }
                _=>{}
            }
        }
    }
    let mut history=state.history(run_start).map_err(|e|Error::Invalid(format!("history: {e}")))?;
    if let Some(d)=&draft{
        run_matches(state,d.run_start,&link.space,profile)?;
        offsets.push(u64::try_from(d.checkpoint.byte_offset)
            .map_err(|_|Error::Integrity("negative draft offset".into()))?);
        history.recommendation=Recommendation::Incomplete;
    }
    Ok(PreparedResume{history,draft,offsets})
}
impl PreparedResume{
    fn finish(self,link:TxtCatalogLink,text:&str)->Result<CatalogReadingState>{
        for offset in self.offsets{boundary(text,offset)?;}
        for candidate in &self.history.candidates{boundary(text,candidate.offset)?;}
        for span in &self.history.coverage{boundary(text,span.start)?;boundary(text,span.end)?;}
        if let Recommendation::Auto{byte_offset,..}=self.history.recommendation{boundary(text,byte_offset)?;}
        Ok(CatalogReadingState{link,history:self.history,draft:self.draft})
    }
}
impl Library{
    pub(crate) fn prepare_txt_publication(&self,space:&TextSpace)->Result<Book>{
        let book=self.db.get(&space.edition.to_string())?;
        exact(&book,space)?;Ok(book)
    }
    pub(crate) fn finish_txt_publication(&mut self,scope:Scope,space:&TextSpace,work_request:Uuid,
        edition_request:Uuid,book:&Book)->Result<TxtCatalogLink>{
        same(book,&self.prepare_txt_publication(space)?)?;
        self.db.publish_txt_catalog(scope,space,work_request,edition_request)
    }
    pub fn publish_txt_catalog(&mut self,scope:Scope,space:&TextSpace,work_request:Uuid,
        edition_request:Uuid)->Result<TxtCatalogLink>{
        let book=self.prepare_txt_publication(space)?;
        self.read_files().read(&book)?;
        self.finish_txt_publication(scope,space,work_request,edition_request,&book)
    }
    pub fn txt_catalog_link(&self,scope:Scope,edition:Uuid)->Result<Option<TxtCatalogLink>>{
        self.db.txt_catalog_link(scope,edition)
    }

    pub(crate) fn prepare_catalog_read(&self,scope:Scope,edition:Uuid,run:Option<OpId>)->Result<PreparedCatalogRead>{
        let stamp=self.db.read_stamp()?;
        let (link,state)=self.db.visible_txt_state(scope,edition)?;
        let book=self.prepare_txt_publication(&link.space)?;
        let resume=if let Some(run_start)=run{
            let profile=Uuid::parse_str(&self.identity()?.profile_id)
                .map_err(|_|Error::Integrity("invalid local profile".into()))?;
            let draft=self.db.history_draft(scope,edition)?;
            Some(prepare_resume(&state,&link,profile,run_start,draft)?)
        }else{None};
        drop(state);
        // Reject observations spanning external commits instead of caching
        // a mixture of multiple SQLite statement snapshots.
        if stamp!=self.db.read_stamp()?{
            return Err(Error::Invalid("catalog changed during read preparation; retry".into()));
        }
        Ok(PreparedCatalogRead{book,link,stamp,resume})
    }

    fn refresh_catalog_read(&self,scope:Scope,edition:Uuid,run:Option<OpId>,prepared:PreparedCatalogRead)
        ->Result<PreparedCatalogRead>{
        if prepared.link.scope!=scope||prepared.link.space.edition!=edition||
            prepared.resume.as_ref().map(|r|r.history.run_start)!=run{
            return Err(Error::Integrity("catalog read observation context mismatch".into()));
        }
        if self.db.read_stamp()?==prepared.stamp{
            // Always recheck the active link and physical receipt/coordinate.
            let link=self.db.active_txt_link(scope,edition)?;
            let book=self.prepare_txt_publication(&link.space)?;
            same(&prepared.book,&book)?;
            if self.db.read_stamp()?==prepared.stamp{
                if link!=prepared.link{return Err(Error::Integrity("catalog link changed without version change".into()));}
                return Ok(prepared);
            }
        }
        // Any own or external DML (including conservative rollback counts)
        // invalidates the observation. Build a fresh compact result; never
        // reuse the old run view or unpublished draft after a change.
        let current=self.prepare_catalog_read(scope,edition,run)?;
        same(&prepared.book,&current.book)?;
        Ok(current)
    }

    pub(crate) fn finish_catalog_read(&self,scope:Scope,edition:Uuid,prepared:PreparedCatalogRead)->Result<()>{
        self.refresh_catalog_read(scope,edition,None,prepared).map(|_|())
    }
    pub fn read_catalog_txt(&self,scope:Scope,edition:Uuid)->Result<String>{
        let prepared=self.prepare_catalog_read(scope,edition,None)?;
        let text=self.read_files().read(&prepared.book)?;
        self.finish_catalog_read(scope,edition,prepared)?;Ok(text)
    }
    pub(crate) fn prepare_catalog_start(&self,scope:Scope,space:&TextSpace)->Result<PreparedCatalogRead>{
        let prepared=self.prepare_catalog_read(scope,space.edition,None)?;
        exact(&prepared.book,space)?;Ok(prepared)
    }
    pub(crate) fn finish_catalog_start(&mut self,scope:Scope,request:Uuid,space:&TextSpace,run:Uuid,
        kind:RunKind,prepared:PreparedCatalogRead)->Result<Operation>{
        let current=self.refresh_catalog_read(scope,space.edition,None,prepared)?;
        exact(&current.book,space)?;
        let profile=Uuid::parse_str(&self.identity()?.profile_id)
            .map_err(|_|Error::Integrity("invalid local profile".into()))?;
        // New local authoring still checks current linked visibility and
        // exact coordinate inside the append transaction. Receipt retries
        // are historical, but the strict start already checked visibility.
        self.db.history_append(scope,request,&LocalHistoryCommand::Record(Event::RunStarted{
            profile,run,kind,space:space.clone()}))
    }
    pub fn start_catalog_run(&mut self,scope:Scope,request:Uuid,space:&TextSpace,run:Uuid,kind:RunKind)->Result<Operation>{
        let prepared=self.prepare_catalog_start(scope,space)?;
        self.read_files().read(&prepared.book)?;
        self.finish_catalog_start(scope,request,space,run,kind,prepared)
    }
    pub(crate) fn finish_catalog_state(&self,scope:Scope,edition:Uuid,run_start:OpId,prepared:PreparedCatalogRead,text:&str)
        ->Result<CatalogReadingState>{
        let current=self.refresh_catalog_read(scope,edition,Some(run_start),prepared)?;
        current.resume.ok_or_else(||Error::Integrity("missing run observation".into()))?.finish(current.link,text)
    }
    pub fn catalog_reading_state(&self,scope:Scope,edition:Uuid,run_start:OpId)->Result<CatalogReadingState>{
        let prepared=self.prepare_catalog_read(scope,edition,Some(run_start))?;
        let text=self.read_files().read(&prepared.book)?;
        self.finish_catalog_state(scope,edition,run_start,prepared,&text)
    }

    // No mixed journal or shared view is retained across file I/O. Unlike
    // exact-run reads, always rebuild a fresh bounded mixed projection at
    // completion: class membership and local drafts can change independently.
    pub(crate) fn finish_catalog_shared_state(&self,scope:Scope,edition:Uuid,anchor:OpId,
        prepared:PreparedCatalogRead,text:&str)->Result<CatalogSharedReadingState>{
        if prepared.link.scope!=scope||prepared.link.space.edition!=edition||prepared.resume.is_some(){
            return Err(Error::Integrity("shared reading observation context mismatch".into()));
        }
        let stamp=self.db.read_stamp()?;
        let (link,state)=self.db.visible_txt_state(scope,edition)?;
        let book=self.prepare_txt_publication(&link.space)?;
        same(&prepared.book,&book)?;
        if prepared.link!=link{
            return Err(Error::Integrity("TXT link changed during shared reading verification".into()));
        }
        let profile=Uuid::parse_str(&self.identity()?.profile_id)
            .map_err(|_|Error::Integrity("invalid local profile".into()))?;
        run_matches(&state,anchor,&link.space,profile)?;
        let mut history=state.verified_initial(anchor,text.as_bytes())
            .map_err(|e|Error::Invalid(format!("shared history: {e}")))?;
        // Consider every edition in the exact class, including the anchor.
        // Drafts from another run on a participating edition still block
        // automatic resume; they are not added to published history.
        let mut editions=std::collections::BTreeSet::new();
        editions.insert(edition);
        for id in &history.runs{
            let Some(MixedOperation::History(Operation{event:Event::RunStarted{space,..},..}))=
                state.accepted().get(id) else{
                return Err(Error::Integrity("shared run inventory changed".into()));
            };
            editions.insert(space.edition);
        }
        let mut drafts=Vec::new();
        for edition in editions{
            if let Some(draft)=self.db.history_draft(scope,edition)?{
                let space=TextSpace{edition,..link.space.clone()};
                run_matches(&state,draft.run_start,&space,profile)?;
                // A local draft must still match its own physical asset;
                // do not infer availability from matching run declarations.
                let draft_book=self.prepare_txt_publication(&space)?;
                if draft_book.hash!=book.hash||draft_book.bytes!=book.bytes{
                    return Err(Error::Integrity("shared draft asset changed".into()));
                }
                boundary(text,u64::try_from(draft.checkpoint.byte_offset)
                    .map_err(|_|Error::Integrity("negative draft offset".into()))?)?;
                drafts.push(draft);
            }
        }
        if !drafts.is_empty(){history.recommendation=Recommendation::Incomplete;}
        if self.db.read_stamp()?!=stamp{
            return Err(Error::Invalid("catalog changed during shared reading verification; retry".into()));
        }
        Ok(CatalogSharedReadingState{link,history,drafts})
    }

    /// Explicit read-only exact initial-run class for a current local TXT.
    /// No implicit seek, alias creation, draft publication or cross-run choice.
    /// The anchor must be an accepted initial run for this local edition/profile.
    pub fn catalog_shared_reading_state(&self,scope:Scope,edition:Uuid,anchor:OpId)
        ->Result<CatalogSharedReadingState>{
        let prepared=self.prepare_catalog_read(scope,edition,None)?;
        let text=self.read_files().read(&prepared.book)?;
        self.finish_catalog_shared_state(scope,edition,anchor,prepared,&text)
    }

    pub(crate) fn shared_choice_receipt(&mut self,command:&CatalogSharedChoice)->Result<Option<Operation>>{
        self.db.shared_choice_receipt(command)
    }

    pub(crate) fn finish_shared_choice(&mut self,command:&CatalogSharedChoice,
        prepared:PreparedCatalogRead,text:&str)->Result<Operation>{
        if prepared.link.scope!=command.intent.context.scope||prepared.link.space.edition!=command.edition
            ||prepared.resume.is_some(){
            return Err(Error::Integrity("shared choice observation context mismatch".into()));
        }
        // The transaction rechecks the exact link, class, local profile
        // and drafts; the prepared observation is not commit authority.
        self.db.commit_shared_choice(command,&prepared.link,text)
    }

    /// Publish one explicit decision. Successful retries return the exact
    /// historical receipt without reopening the book or applying a seek.
    pub fn choose_catalog_shared_resume(&mut self,command:&CatalogSharedChoice)->Result<Operation>{
        if let Some(op)=self.shared_choice_receipt(command)?{return Ok(op);}
        let prepared=self.prepare_catalog_read(command.intent.context.scope,command.edition,None)?;
        let text=self.read_files().read(&prepared.book)?;
        self.finish_shared_choice(command,prepared,&text)
    }
}
