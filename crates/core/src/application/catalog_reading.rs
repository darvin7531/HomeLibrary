//! Current local catalog reading, distinct from legacy inventory and raw
//! history evidence. The file worker verifies immutable bytes, then the
//! owner checks the current link and scope again before returning/committing.
use super::Library;
use crate::{Book,Error,Result,history::*,mixed_journal::{TxtCatalogLink,CatalogReadingState,MixedOperation,MixedReplay}};
use uuid::Uuid;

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
    pub(crate) fn prepare_catalog_read(&self,scope:Scope,edition:Uuid)->Result<Book>{
        let link=self.db.visible_txt_link(scope,edition)?;
        self.prepare_txt_publication(&link.space)
    }
    pub(crate) fn finish_catalog_read(&self,scope:Scope,edition:Uuid,book:&Book)->Result<()>{
        same(book,&self.prepare_catalog_read(scope,edition)?)
    }
    pub fn read_catalog_txt(&self,scope:Scope,edition:Uuid)->Result<String>{
        let book=self.prepare_catalog_read(scope,edition)?;
        let text=self.read_files().read(&book)?;
        self.finish_catalog_read(scope,edition,&book)?;Ok(text)
    }
    pub(crate) fn prepare_catalog_start(&self,scope:Scope,space:&TextSpace)->Result<Book>{
        let book=self.prepare_catalog_read(scope,space.edition)?;
        exact(&book,space)?;Ok(book)
    }
    pub(crate) fn finish_catalog_start(&mut self,scope:Scope,request:Uuid,space:&TextSpace,run:Uuid,
        kind:RunKind,book:&Book)->Result<Operation>{
        same(book,&self.prepare_catalog_start(scope,space)?)?;
        let profile=Uuid::parse_str(&self.identity()?.profile_id)
            .map_err(|_|Error::Integrity("invalid local profile".into()))?;
        self.db.history_append(scope,request,&LocalHistoryCommand::Record(Event::RunStarted{
            profile,run,kind,space:space.clone()}))
    }
    /// Current-state start, including retry: visibility and verified bytes
    /// are required. Raw history_append remains the historical receipt API.
    pub fn start_catalog_run(&mut self,scope:Scope,request:Uuid,space:&TextSpace,run:Uuid,kind:RunKind)->Result<Operation>{
        let book=self.prepare_catalog_start(scope,space)?;
        self.read_files().read(&book)?;
        self.finish_catalog_start(scope,request,space,run,kind,&book)
    }
    pub(crate) fn finish_catalog_state(&self,scope:Scope,edition:Uuid,run_start:OpId,book:&Book,text:&str)
        ->Result<CatalogReadingState>{
        // One complete projection for visibility and the exact run; avoid
        // repeated full replay of the same durable scope at completion.
        let (link,state)=self.db.visible_txt_state(scope,edition)?;
        same(book,&self.prepare_txt_publication(&link.space)?)?;
        let profile=Uuid::parse_str(&self.identity()?.profile_id)
            .map_err(|_|Error::Integrity("invalid local profile".into()))?;
        run_matches(&state,run_start,&link.space,profile)?;
        // Validate every original position/traversal, including superseded
        // facts: normalized coverage can hide an invalid interior endpoint.
        for op in state.accepted().values(){
            if let MixedOperation::History(op)=op{
                match &op.event{
                    Event::PositionRecorded{run_start:r,byte_offset,..} if *r==run_start=>boundary(text,*byte_offset)?,
                    Event::TraversalRecorded{run_start:r,interval,..} if *r==run_start=>{
                        boundary(text,interval.start)?;boundary(text,interval.end)?;
                    }
                    _=>{}
                }
            }
        }
        let mut history=state.history(run_start).map_err(|e|Error::Invalid(format!("history: {e}")))?;
        for candidate in &history.candidates{boundary(text,candidate.offset)?;}
        for span in &history.coverage{boundary(text,span.start)?;boundary(text,span.end)?;}
        if let Recommendation::Auto{byte_offset,..}=history.recommendation{boundary(text,byte_offset)?;}
        let draft=self.db.history_draft(scope,edition)?;
        if let Some(d)=&draft{
            run_matches(&state,d.run_start,&link.space,profile)?;
            boundary(text,u64::try_from(d.checkpoint.byte_offset).map_err(|_|Error::Integrity("negative draft offset".into()))?)?;
            // Even another run's unpublished position must be reviewed.
            history.recommendation=Recommendation::Incomplete;
        }
        Ok(CatalogReadingState{link,history,draft})
    }
    /// Explicit run only, no automatic cross-run choice or legacy fallback.
    pub fn catalog_reading_state(&self,scope:Scope,edition:Uuid,run_start:OpId)->Result<CatalogReadingState>{
        let book=self.prepare_catalog_read(scope,edition)?;
        let text=self.read_files().read(&book)?;
        self.finish_catalog_state(scope,edition,run_start,&book,&text)
    }
}
