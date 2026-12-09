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
