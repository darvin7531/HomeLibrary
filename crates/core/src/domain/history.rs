//! E1 offline reference model. Typed equality is NOT wire byte equality;
//! this module does not authenticate operations or acknowledge durable receipt.
mod model;
mod replay;
mod projection;

pub use model::*;
pub use replay::{Replay, ReplayError, Rejection, replay};

pub use projection::{HistoryError, HistoryView, Candidate, Recommendation, ResumeReason, project_history};
