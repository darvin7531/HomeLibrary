//! Offline catalogue reference projection, not a journal admission API.
//! The caller supplies complete, historically validated, effective facts
//! for one scope. Trust filtering, transport and local command guards belong
//! to later slices. No wall clock, SQL or automatic conflict resolution.
mod model;
mod projection;
pub use model::*;
pub use projection::project_catalog;
