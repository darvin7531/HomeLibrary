//! Shared initial-run choice dialog contract. This is intentionally a
//! preflight intent, NOT an immutable journal event, durable receipt, or seek.
//! A future writer must revalidate it against a freshly verified complete
//! class and drafts in the same transaction that allocates and commits.
use super::{MAX_CHOICE_REFERENCES, MAX_SHARED_RUNS, OpId, Recommendation, Scope, SharedHistory};
use std::collections::BTreeSet;
use thiserror::Error;

/// Independent of the exact-run ResumeChosen policy and wire codec.
pub const SHARED_CHOICE_POLICY: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChoiceContext {
    pub scope: Scope,
    pub policy: u16,
    /// Full exact class, including runs with no candidate yet. Anchor
    /// independence permits a dialog to survive switching local editions.
    pub runs: BTreeSet<OpId>,
    /// All current heads, including opened heads not considered by auto.
    pub candidates: BTreeSet<OpId>,
    /// Applicable exact-run choice heads observed in this class. These
    /// are evidence, not shared choices and must never be superseded here.
    pub local_choices: BTreeSet<OpId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChoiceIntent {
    pub context: SharedChoiceContext,
    pub selected: OpId,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SharedChoiceError {
    #[error("shared history incomplete or unpublished progress exists")]
    Incomplete,
    #[error("shared choice context changed; refresh candidates")]
    Stale,
    #[error("selected candidate is not a current head")]
    UnknownCandidate,
    #[error("shared choice context exceeds reference limit")]
    Capacity,
}

impl SharedHistory {
    /// Dialog snapshot, not an authority or token. Only use a fresh,
    /// verified projection when preparing intent; no persisted state changes.
    pub fn choice_context(&self) -> SharedChoiceContext {
        SharedChoiceContext {
            scope: self.scope,
            policy: SHARED_CHOICE_POLICY,
            runs: self.runs.clone(),
            candidates: self.candidates.iter().map(|candidate| candidate.id).collect(),
            local_choices: self.local_choices.clone(),
        }
    }

    /// Check exact observed class and heads, including local exact-run
    /// decisions. A late empty run changes the context even if all positions
    /// stay equal. No preference for highest offset or selected device.
    pub fn prepare_shared_choice(&self, expected: &SharedChoiceContext, selected: OpId)
        -> Result<SharedChoiceIntent, SharedChoiceError> {
        if self.recommendation == Recommendation::Incomplete {
            return Err(SharedChoiceError::Incomplete);
        }
        let current = self.choice_context();
        if &current != expected {
            return Err(SharedChoiceError::Stale);
        }
        if !current.candidates.contains(&selected) {
            return Err(SharedChoiceError::UnknownCandidate);
        }
        if current.runs.len() > MAX_SHARED_RUNS
            || current.candidates.len() > MAX_CHOICE_REFERENCES
            || current.local_choices.len() > MAX_CHOICE_REFERENCES
        {
            return Err(SharedChoiceError::Capacity);
        }
        Ok(SharedChoiceIntent { context: current, selected })
    }
}
