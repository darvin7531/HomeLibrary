//! Offline catalogue reference projection, not a journal admission API.
//! The caller supplies complete, historically validated, effective facts
//! for one scope. Trust filtering, transport and durable command execution belong
//! to later slices. Local commands below only prepare typed facts. No wall clock, SQL or automatic conflict resolution.
mod model;
mod projection;
pub use model::*;
pub use projection::project_catalog;

mod command;
pub use command::*;
pub(crate) use command::prepare_event_from_complete_view;

pub(crate) use projection::{validate as validate_catalog_fact, Reducer as CatalogReducer};

mod command_digest;
pub use command_digest::{catalog_command_digest, CatalogCommandDigestError, MAX_CATALOG_COMMAND_BYTES};
