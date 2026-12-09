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
