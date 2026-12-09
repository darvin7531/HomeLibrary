//! Read-only retained journal inventory. Measurements, not compaction authority.
//! No fact can be discarded merely because a limit has been reached.
use crate::history::JournalScope;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct RetentionUsage {
    pub used:usize,
    pub limit:usize,
}
impl RetentionUsage {
    pub fn remaining(&self)->usize{self.limit.saturating_sub(self.used)}
    pub fn exceeded(&self)->bool{self.used>self.limit}
}

#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct RetainedOrigin {
    pub records:usize,
    /// Largest stored sequence, including rejected/pending evidence.
    pub highest:u64,
    /// Contiguous stored prefix, NOT the accepted causal frontier.
    pub stored_prefix:u64,
}
impl RetainedOrigin {
    pub fn missing_slots(&self)->u64{self.highest.saturating_sub(self.records as u64)}
}

#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct RetainedLocalRows {
    pub requests:usize,
    pub catalog_bindings:usize,
    pub freezes:usize,
    pub drafts:usize,
    pub producers:usize,
    pub txt_links:usize,
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RetainedScope {
    pub entry:JournalScope,
    /// Domain-separated fingerprint of ordered checked canonical bytes.
    /// No peer authority or proof of semantic completeness.
    pub source_digest:[u8;32],
    pub records:usize,
    pub encoded_bytes:usize,
    pub history_records:usize,
    pub catalog_records:usize,
    pub shared_decisions:usize,
    pub origins:BTreeMap<Uuid,RetainedOrigin>,
    pub metadata:RetentionUsage,
    pub catalog_edges:RetentionUsage,
    pub required_edges:usize,
    /// Applicable graph ceiling, including history-only scopes.
    pub required_edge_limit:usize,
    pub semantic_edges:usize,
    pub transport_edges:usize,
    /// None for legacy-only scope: mixed edge ceiling is not enforced there.
    pub mixed_edge_limit:Option<usize>,
    pub fits_replay_budget:bool,
    /// Counts only, not a validation of every receipt or local binding.
    pub local:RetainedLocalRows,
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RetentionInventory {
    pub records:RetentionUsage,
    pub encoded_bytes:RetentionUsage,
    pub scopes:RetentionUsage,
    pub drafts:RetentionUsage,
    pub producers:RetentionUsage,
    pub entries:Vec<RetainedScope>,
}
