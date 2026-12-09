use crate::history::{Scope,TextSpace,OpId};
use uuid::Uuid;

/// Local immutable association, not proof of present visibility or authority.
/// The two creation IDs identify the exact catalog facts; the local TXT
/// coordinate keeps its original edition UUID, hash and byte length.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct TxtCatalogLink {
    pub scope:Scope,
    pub space:TextSpace,
    pub work:Uuid,
    pub work_creation:OpId,
    pub edition_creation:OpId,
}

/// One exact run, never an automatic merge of other runs or legacy offsets.
/// An unpublished draft is separate evidence and suppresses auto resume.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CatalogReadingState {
    pub link:TxtCatalogLink,
    pub history:crate::history::HistoryView,
    pub draft:Option<crate::history::ProgressDraft>,
}

/// Exact-coordinate initial-run view anchored to one visible local TXT link.
/// Drafts are local, unpublished evidence; they never become shared coverage
/// or candidate positions. A draft on any participating edition suppresses auto.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CatalogSharedReadingState {
    pub link:TxtCatalogLink,
    pub history:crate::history::SharedHistory,
    pub drafts:Vec<crate::history::ProgressDraft>,
}

impl CatalogSharedReadingState {
    /// Preflight only against this verified snapshot. The future durable
    /// writer must obtain a fresh snapshot and revalidate atomically.
    pub fn prepare_shared_choice(&self,expected:&crate::history::SharedChoiceContext,selected:OpId)
        ->Result<crate::history::SharedChoiceIntent,crate::history::SharedChoiceError>{
        if !self.drafts.is_empty(){
            return Err(crate::history::SharedChoiceError::Incomplete);
        }
        self.history.prepare_shared_choice(expected,selected)
    }
}

/// Local publication command. The request binds the immutable choice intent;
/// edition and anchor select a verified local asset for new publication only.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CatalogSharedChoice {
    pub request:Uuid,
    pub edition:Uuid,
    pub anchor:OpId,
    pub intent:crate::history::SharedChoiceIntent,
}

impl CatalogSharedChoice {
    pub(crate) fn validate(&self)->crate::Result<()>{
        use crate::history::{MAX_CHOICE_REFERENCES,MAX_SHARED_RUNS,MAX_SHARED_CHOICE_REFERENCES,SHARED_CHOICE_POLICY,MAX_INTEGER};
        let c=&self.intent.context;
        let valid=|id:&OpId| !id.origin.is_nil()&&(1..=MAX_INTEGER).contains(&id.seq);
        if self.request.is_nil()||self.edition.is_nil()||c.scope.library.is_nil()||c.scope.epoch.is_nil()
            ||c.policy!=SHARED_CHOICE_POLICY||!c.runs.contains(&self.anchor)||!c.candidates.contains(&self.intent.selected)
            ||c.runs.len()>MAX_SHARED_RUNS||c.candidates.len()>MAX_CHOICE_REFERENCES
            ||c.local_choices.len()>MAX_CHOICE_REFERENCES||c.shared_choices.len()>MAX_CHOICE_REFERENCES
            ||c.runs.len()+c.candidates.len()+c.local_choices.len()+c.shared_choices.len()>MAX_SHARED_CHOICE_REFERENCES
            ||!c.runs.iter().chain(&c.candidates).chain(&c.local_choices).chain(&c.shared_choices).all(valid){
            return Err(crate::Error::Invalid("invalid shared choice command".into()));
        }
        Ok(())
    }
}
