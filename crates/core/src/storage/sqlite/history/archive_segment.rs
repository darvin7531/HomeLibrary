//! Read-only canonical range export. No file publication or source mutation.
use super::{Db,read_records};
use crate::{Error,Result,mixed_journal::{ArchiveRange,MAX_ARCHIVE_SEGMENT_PAYLOAD,
    encode_archive_segment,read_archive_segment,ArchiveSegmentManifest}};

impl Db{
    pub(crate) fn build_archive_segment(&self,range:ArchiveRange)->Result<Vec<u8>>{
        let count=range.record_count().map_err(|e|Error::Invalid(e.to_string()))?;
        let stamp=self.read_stamp()?;
        self.check_read_scope(range.scope)?;
        let mut records=Vec::with_capacity(count);
        let mut remaining=MAX_ARCHIVE_SEGMENT_PAYLOAD;
        // Check the whole scope's original records, but retain only bounded
        // selected bytes. This is diagnostic export, not the future hot path.
        read_records(&self.conn,range.scope,|record,op|{
            let id=op.id();
            if id.origin==range.origin&&(range.first..=range.last).contains(&id.seq){
                if record.len()>remaining{return Err(Error::Invalid("archive payload capacity exceeded".into()));}
                remaining-=record.len();records.push(record);
            }
            Ok(())
        })?;
        let encoded=encode_archive_segment(range,&records)
            .map_err(|e|Error::Invalid(format!("archive range export: {e}")))?;
        if self.read_stamp()?!=stamp{return Err(Error::Integrity("source changed during archive export; retry".into()));}
        Ok(encoded)
    }

    /// Check exact equality to current checked canonical source. Internal
    /// segment checksums alone do not authenticate an external replacement.
    pub(crate) fn verify_archive_segment(&self,range:ArchiveRange,encoded:&[u8])
        ->Result<ArchiveSegmentManifest>{
        let decoded=read_archive_segment(range,encoded)
            .map_err(|e|Error::Integrity(format!("archive segment: {e}")))?;
        let expected=self.build_archive_segment(range)?;
        if expected!=encoded{return Err(Error::Integrity("archive segment differs from original source".into()));}
        Ok(decoded.manifest().clone())
    }
}
