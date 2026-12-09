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
        if Sha256::digest(&bytes).as_slice()!=&frame[4..]{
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
