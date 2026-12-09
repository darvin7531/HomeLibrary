//! Canonical range export and disposable sealed copies; no source mutation.
mod publication;
mod checkpoint;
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

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Library,Runtime,RuntimeConfig,history::*};
    use std::collections::BTreeMap;
    use uuid::Uuid;
    fn u(n:u128)->Uuid{Uuid::from_u128(n)}
    #[test]
    fn exact_range_export_and_verification_across_restore_and_runtime(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
        let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
        let origin=u(99);let id=|seq|OpId{origin,seq};
        let encode=|seq,event|encode_operation(&Operation{scope,id:id(seq),schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event}).unwrap();
        let run=encode(1,Event::RunStarted{profile:u(1),run:u(2),kind:RunKind::Initial,
            space:TextSpace{edition:u(3),resource_hash:[4;32],byte_len:100}});
        let position=|seq,byte_offset|encode(seq,Event::PositionRecorded{run_start:id(1),
            session:u(5),byte_offset,kind:PositionKind::Active,supersedes:None});
        let p=position(2,10);let late=position(4,20);
        lib.mixed_store(scope,&[late.clone(),p.clone(),run.clone()]).unwrap();
        let range=ArchiveRange{scope,origin,first:1,last:2};
        let before=lib.mixed_records(scope).unwrap();
        let encoded=lib.build_archive_segment(range).unwrap();
        let manifest=lib.verify_archive_segment(range,&encoded).unwrap();
        assert_eq!(manifest.records,2);
        assert_eq!(read_archive_segment(range,encoded.as_slice()).unwrap().records(),&[run.clone(),p.clone()]);
        let tail=ArchiveRange{first:4,last:4,..range};
        assert_eq!(read_archive_segment(tail,lib.build_archive_segment(tail).unwrap().as_slice())
            .unwrap().into_records(),vec![late]);
        assert!(lib.build_archive_segment(ArchiveRange{last:4,..range}).is_err());
        let forged=encode_archive_segment(range,&[run,position(2,30)]).unwrap();
        assert!(read_archive_segment(range,forged.as_slice()).is_ok());
        assert!(matches!(lib.verify_archive_segment(range,&forged),Err(Error::Integrity(message))
            if message.contains("differs from original")));
        assert_eq!(lib.mixed_records(scope).unwrap(),before);
        let backup=dir.path().join("backup");let restored=dir.path().join("restored");
        lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
        let copy=Library::open(&restored).unwrap();
        assert_eq!(copy.build_archive_segment(range).unwrap(),encoded);
        assert_eq!(copy.verify_archive_segment(range,&encoded).unwrap(),manifest);
        drop(copy);drop(lib);
        let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
        assert_eq!(h.build_archive_segment(range).unwrap().wait().unwrap(),encoded);
        assert_eq!(h.verify_archive_segment(range,encoded.clone()).unwrap().wait().unwrap(),manifest);
        assert!(h.verify_archive_segment(range,vec![0;crate::mixed_journal::MAX_ARCHIVE_SEGMENT_BYTES+1]).is_err());
        assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap(),before);
        rt.shutdown().unwrap();
        let external=rusqlite::Connection::open(root.join("library.db")).unwrap();
        external.execute("UPDATE history_operation SET digest=zeroblob(32) WHERE seq=4",[]).unwrap();
        drop(external);
        let lib=Library::open(&root).unwrap();
        assert!(matches!(lib.build_archive_segment(range),Err(Error::Integrity(message)) if message.contains("journal record digest mismatch")));
        assert!(lib.verify_archive_segment(range,&encoded).is_err());
    }
}
