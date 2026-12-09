//! Lossless canonical record segments, independent of SQLite and replay.
//! An internally valid segment is evidence only, not a checkpoint, a trusted
//! manifest, an accepted prefix or permission to remove the source records.
use super::{decode_mixed,MAX_MIXED_RECORD_BYTES,MAX_MIXED_BATCH_BYTES,MixedCodecError};
use crate::history::{Scope,OpId,MAX_INTEGER,MAX_JOURNAL_BATCH};
use sha2::{Digest,Sha256};
use std::io::{self,Read};
use thiserror::Error;
use uuid::Uuid;

const MAGIC:&[u8;4]=b"HLAS";
const VERSION:u16=1;
const HEADER:usize=68;
const RECORD_HEADER:usize=36;
const CHECKSUM:usize=32;
pub const MAX_ARCHIVE_SEGMENT_RECORDS:usize=MAX_JOURNAL_BATCH;
pub const MAX_ARCHIVE_SEGMENT_PAYLOAD:usize=MAX_MIXED_BATCH_BYTES;
pub const MAX_ARCHIVE_SEGMENT_BYTES:usize=HEADER+MAX_ARCHIVE_SEGMENT_RECORDS*RECORD_HEADER+
    MAX_ARCHIVE_SEGMENT_PAYLOAD+CHECKSUM;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ArchiveRange{
    pub scope:Scope,
    pub origin:Uuid,
    pub first:u64,
    pub last:u64,
}
impl ArchiveRange{
    pub fn record_count(&self)->Result<usize,ArchiveSegmentError>{
        if self.scope.library.is_nil()||self.scope.epoch.is_nil()||self.origin.is_nil()||
            self.first==0||self.first>self.last||self.last>MAX_INTEGER{
            return Err(ArchiveSegmentError::Range);
        }
        let count=self.last-self.first+1;
        if count>MAX_ARCHIVE_SEGMENT_RECORDS as u64{return Err(ArchiveSegmentError::Capacity);}
        Ok(count as usize)
    }
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveSegmentManifest{
    pub range:ArchiveRange,
    pub records:usize,
    pub payload_bytes:usize,
    pub encoded_bytes:usize,
    /// SHA-256 of header and all record frames, excluding this trailer.
    /// Compare to a separately trusted manifest when one exists.
    pub digest:[u8;32],
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveSegment{
    manifest:ArchiveSegmentManifest,
    records:Vec<Vec<u8>>,
}
impl ArchiveSegment{
    pub fn manifest(&self)->&ArchiveSegmentManifest{&self.manifest}
    pub fn records(&self)->&[Vec<u8>]{&self.records}
    pub fn into_records(self)->Vec<Vec<u8>>{self.records}
}

#[derive(Debug,Error)]
pub enum ArchiveSegmentError{
    #[error("invalid archive segment range")]
    Range,
    #[error("archive segment exceeds capacity")]
    Capacity,
    #[error("unsupported archive segment format or version")]
    Format,
    #[error("archive segment does not match expected range")]
    Context,
    #[error("archive segment record sequence or origin mismatch")]
    Key,
    #[error("archive segment checksum mismatch")]
    Digest,
    #[error("archive segment payload length mismatch")]
    Length,
    #[error("truncated archive segment")]
    Truncated,
    #[error("trailing archive segment bytes")]
    Trailing,
    #[error(transparent)]
    Record(#[from] MixedCodecError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn check_record(range:ArchiveRange,index:usize,bytes:&[u8])->Result<(),ArchiveSegmentError>{
    if bytes.is_empty()||bytes.len()>MAX_MIXED_RECORD_BYTES{return Err(ArchiveSegmentError::Capacity);}
    let op=decode_mixed(range.scope,bytes)?;
    if op.id()!=(OpId{origin:range.origin,seq:range.first+index as u64}){
        return Err(ArchiveSegmentError::Key);
    }
    Ok(())
}

/// Input is already in strictly contiguous origin/sequence order. Never
/// sort, deduplicate, repair, normalize or serialize records a second time.
pub fn encode_archive_segment(range:ArchiveRange,records:&[Vec<u8>])
    ->Result<Vec<u8>,ArchiveSegmentError>{
    let count=range.record_count()?;
    if records.len()!=count{return Err(ArchiveSegmentError::Length);}
    let mut payload=0usize;
    for (i,record) in records.iter().enumerate(){
        if record.len()>MAX_ARCHIVE_SEGMENT_PAYLOAD-payload{return Err(ArchiveSegmentError::Capacity);}
        check_record(range,i,record)?;
        payload+=record.len();
    }
    let size=HEADER+count*RECORD_HEADER+payload+CHECKSUM;
    let mut out=Vec::with_capacity(size);
    out.extend_from_slice(MAGIC);out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(range.scope.library.as_bytes());out.extend_from_slice(range.scope.epoch.as_bytes());
    out.extend_from_slice(range.origin.as_bytes());out.extend_from_slice(&range.first.to_be_bytes());
    out.extend_from_slice(&(count as u16).to_be_bytes());out.extend_from_slice(&(payload as u32).to_be_bytes());
    for record in records{
        out.extend_from_slice(&(record.len() as u32).to_be_bytes());
        out.extend_from_slice(&Sha256::digest(record));
        out.extend_from_slice(record);
    }
    let digest=Sha256::digest(&out);
    out.extend_from_slice(&digest);
    debug_assert_eq!(out.len(),size);
    Ok(out)
}

fn exact(reader:&mut impl Read,bytes:&mut [u8])->Result<(),ArchiveSegmentError>{
    reader.read_exact(bytes).map_err(|e|if e.kind()==io::ErrorKind::UnexpectedEof{
        ArchiveSegmentError::Truncated
    }else{e.into()})
}
fn take<const N:usize>(reader:&mut impl Read)->Result<[u8;N],ArchiveSegmentError>{
    let mut bytes=[0u8;N];exact(reader,&mut bytes)?;Ok(bytes)
}

/// Bounded streaming reader, no seek or read_to_end. Returns no records until
/// the entire segment, checksum and EOF have been verified. Caller provides
/// expected historical identity/range; a self-consistent forged segment still
/// needs comparison to original evidence or an independently trusted manifest.
pub fn read_archive_segment(expected:ArchiveRange,mut reader:impl Read)
    ->Result<ArchiveSegment,ArchiveSegmentError>{
    let count=expected.record_count()?;
    let header=take::<HEADER>(&mut reader)?;
    if &header[..4]!=MAGIC||u16::from_be_bytes(header[4..6].try_into().expect("fixed header"))!=VERSION{
        return Err(ArchiveSegmentError::Format);
    }
    if &header[6..22]!=expected.scope.library.as_bytes()||
        &header[22..38]!=expected.scope.epoch.as_bytes()||
        &header[38..54]!=expected.origin.as_bytes()||
        u64::from_be_bytes(header[54..62].try_into().expect("fixed header"))!=expected.first||
        u16::from_be_bytes(header[62..64].try_into().expect("fixed header")) as usize!=count{
        return Err(ArchiveSegmentError::Context);
    }
    let payload=u32::from_be_bytes(header[64..68].try_into().expect("fixed header")) as usize;
    if payload<count||payload>MAX_ARCHIVE_SEGMENT_PAYLOAD{return Err(ArchiveSegmentError::Capacity);}
    let mut hash=Sha256::new();hash.update(header);
    let mut records=Vec::with_capacity(count);
    let mut remaining=payload;
    for index in 0..count{
        let frame=take::<RECORD_HEADER>(&mut reader)?;
        let len=u32::from_be_bytes(frame[..4].try_into().expect("fixed frame")) as usize;
        if len==0||len>MAX_MIXED_RECORD_BYTES||len>remaining{
            return Err(ArchiveSegmentError::Capacity);
        }
        let mut bytes=vec![0;len];
        exact(&mut reader,&mut bytes)?;
        let record_digest:[u8;32]=Sha256::digest(&bytes).into();
        if record_digest!=frame[4..]{
            return Err(ArchiveSegmentError::Digest);
        }
        check_record(expected,index,&bytes)?;
        hash.update(frame);hash.update(&bytes);
        remaining-=len;records.push(bytes);
    }
    if remaining!=0{return Err(ArchiveSegmentError::Length);}
    let checksum=take::<CHECKSUM>(&mut reader)?;
    let actual:[u8;32]=hash.finalize().into();
    if actual!=checksum{return Err(ArchiveSegmentError::Digest);}
    match reader.read_exact(&mut [0u8;1]){
        Ok(())=>return Err(ArchiveSegmentError::Trailing),
        Err(e) if e.kind()==io::ErrorKind::UnexpectedEof=>{},
        Err(e)=>return Err(e.into()),
    }
    Ok(ArchiveSegment{manifest:ArchiveSegmentManifest{range:expected,records:count,
        payload_bytes:payload,encoded_bytes:HEADER+count*RECORD_HEADER+payload+CHECKSUM,
        digest:checksum},records})
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{history::{Operation,Event,RunKind,TextSpace,PositionKind,OP_SCHEMA,encode_operation},
        catalog::{CatalogEvent,CatalogFact,EntityId,EntityKind,Field,Value},
        mixed_journal::{CatalogEnvelope,CATALOG_ENVELOPE_SCHEMA,MixedOperation,encode_mixed}};
    use std::collections::BTreeMap;
    fn u(n:u128)->Uuid{Uuid::from_u128(n)}
    fn range(first:u64,last:u64)->ArchiveRange{
        ArchiveRange{scope:Scope{library:u(1),epoch:u(2)},origin:u(99),first,last}
    }
    fn id(seq:u64)->OpId{OpId{origin:u(99),seq}}
    fn run(seq:u64)->Vec<u8>{
        encode_operation(&Operation{scope:range(1,1).scope,id:id(seq),schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event:Event::RunStarted{profile:u(3),run:u(4),kind:RunKind::Initial,
                space:TextSpace{edition:u(5),resource_hash:[6;32],byte_len:100}}}).unwrap()
    }
    fn pos(seq:u64,offset:u64)->Vec<u8>{
        encode_operation(&Operation{scope:range(1,1).scope,id:id(seq),schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event:Event::PositionRecorded{run_start:id(1),session:u(7),
                byte_offset:offset,kind:PositionKind::Active,supersedes:None}}).unwrap()
    }
    fn resign(bytes:&mut [u8]){
        let end=bytes.len()-CHECKSUM;
        let digest=Sha256::digest(&bytes[..end]);bytes[end..].copy_from_slice(&digest);
    }
    #[test]
    fn golden_segment_preserves_original_canonical_record_bytes(){
        let records=vec![run(1)];
        let bytes=encode_archive_segment(range(1,1),&records).unwrap();
        assert_eq!(bytes.len(),289);
        assert_eq!(records[0].len(),153);
        assert_eq!(format!("{:x}",Sha256::digest(&bytes[..bytes.len()-32])),
            "73bb6719ad4a41849f63e8fd1cab9e0464565c90fa3cfe8ab1ef88fa15c38f45");
        let segment=read_archive_segment(range(1,1),bytes.as_slice()).unwrap();
        assert_eq!(segment.records(),records);
        assert_eq!(segment.manifest().range,range(1,1));
        assert_eq!(segment.manifest().payload_bytes,153);
        assert_eq!(segment.manifest().encoded_bytes,289);
        assert_eq!(segment.manifest().records,1);
        assert_eq!(segment.manifest().digest.as_slice(),&bytes[bytes.len()-32..]);
        assert_eq!(encode_archive_segment(range(1,1),segment.records()).unwrap(),bytes);
    }

    #[test]
    fn mixed_segment_and_short_reads_preserve_opaque_records_in_order(){
        let scope=range(1,3).scope;
        let catalog=encode_mixed(&MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
            delivery:BTreeMap::new(),fact:CatalogFact{scope,id:id(2),event:CatalogEvent::Create{
                entity:EntityId{kind:EntityKind::Work,id:u(88)},parent:None,
                fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])}}})).unwrap();
        let records=vec![run(1),catalog,pos(3,10)];
        let bytes=encode_archive_segment(range(1,3),&records).unwrap();
        struct Short<R>(R);
        impl<R:Read> Read for Short<R>{
            fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
                let n=buf.len().min(3);self.0.read(&mut buf[..n])
            }
        }
        let segment=read_archive_segment(range(1,3),Short(bytes.as_slice())).unwrap();
        assert_eq!(segment.into_records(),records);
        let mut reordered=records.clone();reordered.swap(0,1);
        assert!(matches!(encode_archive_segment(range(1,3),&reordered),Err(ArchiveSegmentError::Key)));
        let gap=vec![records[0].clone(),records[2].clone()];
        assert!(encode_archive_segment(range(1,2),&gap).is_err());
        assert!(encode_archive_segment(range(1,3),&gap).is_err());
        let duplicate=vec![records[0].clone(),records[0].clone()];
        assert!(encode_archive_segment(range(1,2),&duplicate).is_err());
        // A non-prefix segment is evidence only, even without predecessor.
        let tail=vec![records[2].clone()];
        let bytes=encode_archive_segment(range(3,3),&tail).unwrap();
        assert_eq!(read_archive_segment(range(3,3),bytes.as_slice()).unwrap().into_records(),tail);
    }

    #[test]
    fn refuses_truncation_trailing_unknown_context_and_forged_frames(){
        let records=vec![run(1),pos(2,10)];
        let bytes=encode_archive_segment(range(1,2),&records).unwrap();
        for len in 0..bytes.len(){
            assert!(read_archive_segment(range(1,2),&bytes[..len]).is_err(),"accepted truncated length {len}");
        }
        let mut trailing=bytes.clone();trailing.push(0);
        assert!(matches!(read_archive_segment(range(1,2),trailing.as_slice()),Err(ArchiveSegmentError::Trailing)));
        let mut version=bytes.clone();version[5]=2;
        assert!(matches!(read_archive_segment(range(1,2),version.as_slice()),Err(ArchiveSegmentError::Format)));
        let wrong=ArchiveRange{origin:u(90),..range(1,2)};
        assert!(matches!(read_archive_segment(wrong,bytes.as_slice()),Err(ArchiveSegmentError::Context)));
        let wrong=ArchiveRange{scope:Scope{library:u(1),epoch:u(90)},..range(1,2)};
        assert!(matches!(read_archive_segment(wrong,bytes.as_slice()),Err(ArchiveSegmentError::Context)));
        let mut bad=bytes.clone();bad[HEADER+RECORD_HEADER]^=1;resign(&mut bad);
        assert!(matches!(read_archive_segment(range(1,2),bad.as_slice()),Err(ArchiveSegmentError::Digest)));
        let mut bad=bytes.clone();bad[HEADER..HEADER+4].copy_from_slice(&u32::MAX.to_be_bytes());
        resign(&mut bad);
        assert!(matches!(read_archive_segment(range(1,2),bad.as_slice()),Err(ArchiveSegmentError::Capacity)));
        let mut bad=bytes.clone();
        let start=HEADER+RECORD_HEADER;
        let record=run(2);
        bad[start..start+record.len()].copy_from_slice(&record);
        bad[HEADER+4..start].copy_from_slice(&Sha256::digest(&record));resign(&mut bad);
        assert!(matches!(read_archive_segment(range(1,2),bad.as_slice()),Err(ArchiveSegmentError::Key)));
        // A self-consistent substitution with the same key is not detected
        // without comparison to original bytes / separately trusted digest.
        let forged=encode_archive_segment(range(1,2),&[run(1),pos(2,20)]).unwrap();
        let original=read_archive_segment(range(1,2),bytes.as_slice()).unwrap();
        let replaced=read_archive_segment(range(1,2),forged.as_slice()).unwrap();
        assert_ne!(original.manifest().digest,replaced.manifest().digest);
        assert_ne!(original.records(),replaced.records());
    }

    #[test]
    fn exact_record_limit_and_payload_guard_precede_allocation(){
        let records:Vec<_>=(1..=64).map(run).collect();
        let bytes=encode_archive_segment(range(1,64),&records).unwrap();
        assert_eq!(read_archive_segment(range(1,64),bytes.as_slice()).unwrap().records(),records);
        assert!(matches!(range(1,65).record_count(),Err(ArchiveSegmentError::Capacity)));
        assert!(range(0,1).record_count().is_err());
        assert!(range(2,1).record_count().is_err());
        assert!(range(MAX_INTEGER,MAX_INTEGER).record_count().is_ok());
        assert!(range(MAX_INTEGER,MAX_INTEGER+1).record_count().is_err());
        let mut header=bytes[..HEADER].to_vec();
        header[64..68].copy_from_slice(&((MAX_ARCHIVE_SEGMENT_PAYLOAD+1) as u32).to_be_bytes());
        assert!(matches!(read_archive_segment(range(1,64),header.as_slice()),Err(ArchiveSegmentError::Capacity)));
        assert_eq!(MAX_ARCHIVE_SEGMENT_BYTES,1_050_980);
    }
}
