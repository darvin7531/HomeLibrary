//! Experimental mixed replay and canonical record codec. Neither trust
//! admission, SQLite persistence nor a durable ACK.
mod model;
mod replay;
mod budget;
mod index;
mod shadow;
pub use shadow::{ShadowReplay,ShadowReplayError,ShadowReplayUpdate,ShadowReplayProfile};
pub use index::{JournalIndexReport,JournalIndexUpdate};
pub(crate) use index::IndexedFact;
mod archive_checkpoint;
pub use archive_checkpoint::{ArchiveCheckpointPlan,ArchiveCheckpointReplay,MAX_CHECKPOINT_SEGMENTS};
pub(crate) use archive_checkpoint::in_prefix;
mod archive_segment;
pub use archive_segment::{ArchiveRange,ArchiveSegment,ArchiveSegmentManifest,ArchiveSegmentError,
    MAX_ARCHIVE_SEGMENT_RECORDS,MAX_ARCHIVE_SEGMENT_PAYLOAD,MAX_ARCHIVE_SEGMENT_BYTES,
    encode_archive_segment,read_archive_segment};
mod retention;
mod retention_cut;
pub use retention_cut::{RetentionCut,RetentionCutReport,CutEdges,RetentionPin};
pub(crate) use retention_cut::analyze as analyze_retention_cut;
pub use retention::{RetentionInventory,RetentionUsage,RetainedScope,RetainedOrigin,RetainedLocalRows};
mod recovery;
mod txt_bridge;
pub use txt_bridge::{TxtCatalogLink,CatalogReadingState,CatalogSharedReadingState,CatalogSharedChoice};
pub use recovery::{RecoveryPreview,RecoveryCandidate,RecoverySelection,RecoveryPlan,MAX_RECOVERY_SELECTIONS};
pub(crate) use recovery::{preview_records,prepare_recovery,recovery_plan_digest};
pub(crate) use budget::ReplayBudget;
pub use model::*;
pub use replay::replay_mixed;

mod codec;
pub use codec::{MixedCodecError, MAX_MIXED_RECORD_BYTES, MAX_CATALOG_RECORD_BYTES, encode_mixed, decode_mixed};

// Queue and storage boundaries share the same bounded batch contract.
// 1 MiB is an experimental payload ceiling, not a network frame size.
pub const MAX_MIXED_BATCH_BYTES:usize=1024*1024;
pub(crate) fn check_mixed_batch(records:&[Vec<u8>])->crate::Result<()>{
    if records.is_empty()||records.len()>crate::history::MAX_JOURNAL_BATCH{
        return Err(crate::Error::Invalid("mixed batch must contain 1..=64 records".into()));
    }
    let mut remaining=MAX_MIXED_BATCH_BYTES;
    for record in records{
        if record.is_empty()||record.len()>MAX_MIXED_RECORD_BYTES||record.len()>remaining{
            return Err(crate::Error::Invalid("mixed batch byte capacity exceeded".into()));
        }
        remaining-=record.len();
    }
    Ok(())
}
