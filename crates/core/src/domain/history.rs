//! E1 offline reference model. Typed equality is NOT wire byte equality;
//! this module does not authenticate operations or acknowledge durable receipt.
mod model;
mod replay;
mod projection;
mod choice;
mod equivalence;
mod shared;
mod shared_choice;
mod codec;
mod journal;
mod draft;
mod producer;

pub use model::*;
pub use replay::{Replay, ReplayError, Rejection, replay};

pub use projection::{HistoryError, HistoryView, Candidate, Recommendation, ResumeReason, project_history};
pub(crate) use projection::from_replay as project_history_from_replay;

pub use choice::{ChoiceContext, ChoiceError, prepare_choice};
pub use equivalence::{RunRelation, compare_runs};

pub(crate) use shared::from_accepted as project_verified_initial_from_accepted;
pub use shared_choice::{SharedChoiceContext,SharedChoiceIntent,SharedChoiceError,SHARED_CHOICE_POLICY,MAX_SHARED_CHOICE_REFERENCES};
pub use shared::{SharedHistory, SharedHistoryError, MAX_SHARED_RUNS, MAX_VERIFIED_TEXT_BYTES, project_verified_initial};

pub use codec::{CodecError, MAX_OPERATION_BYTES, encode_operation, decode_operation};

pub use journal::{JournalScope, JournalReceipt, LocalHistoryCommand, MAX_JOURNAL_SCOPES, MAX_JOURNAL_RECORDS, MAX_JOURNAL_BATCH};
pub(crate) use journal::check_batch;

pub use draft::{DraftWrite,ProgressDraft,FreezeDraft,MAX_HISTORY_DRAFTS};

pub use producer::{ProducerClaim,ProducerLease,MAX_HISTORY_PRODUCERS};

pub(crate) use replay::{validate as validate_history_operation, semantics as history_semantics};

pub(crate) use choice::prepare_choice_from_context;
