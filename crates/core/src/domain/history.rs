//! E1 offline reference model. Typed equality is NOT wire byte equality;
//! this module does not authenticate operations or acknowledge durable receipt.
mod model;
mod replay;
mod projection;
mod choice;
mod equivalence;

pub use model::*;
pub use replay::{Replay, ReplayError, Rejection, replay};

pub use projection::{HistoryError, HistoryView, Candidate, Recommendation, ResumeReason, project_history};

pub use choice::{ChoiceContext, ChoiceError, prepare_choice};
pub use equivalence::{RunRelation, compare_runs};
