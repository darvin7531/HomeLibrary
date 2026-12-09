//! Experimental canonical binary operation record, version HLJ1.
//! Encoding validity is not semantic admission or authentication.
use super::model::*;
use super::replay::{ReplayError,validate};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;
use uuid::Uuid;

const MAGIC: &[u8;4]=b"HLJ1";
pub const MAX_OPERATION_BYTES:usize=4096;

#[derive(Debug,Clone,PartialEq,Eq,Error)]
pub enum CodecError {
    #[error("operation exceeds byte limit")]
    Capacity,
    #[error("truncated operation")]
    Truncated,
    #[error("unknown record format")]
    Format,
    #[error("unknown tag or noncanonical field")]
    NonCanonical,
    #[error("trailing bytes")]
    Trailing,
    #[error(transparent)]
    Envelope(#[from] ReplayError),
}

fn uuid(out:&mut Vec<u8>,v:Uuid){out.extend(v.as_bytes());}
fn n(out:&mut Vec<u8>,v:u64){out.extend(v.to_be_bytes());}
fn key(out:&mut Vec<u8>,v:OpId){uuid(out,v.origin);n(out,v.seq);}
fn optional(out:&mut Vec<u8>,v:Option<OpId>){
    match v {None=>out.push(0),Some(id)=>{out.push(1);key(out,id);}}
}
fn keys(out:&mut Vec<u8>,set:&BTreeSet<OpId>){
    out.push(set.len() as u8);
    for id in set {key(out,*id);}
}

/// Fixed-width UUIDs and big-endian integers; sorted unique maps and sets.
/// Scope is encoded, but expected scope must be supplied by the receiver.
pub fn encode_operation(op:&Operation)->Result<Vec<u8>,CodecError>{
    validate(op.scope,op)?;
    let mut out=Vec::new();
    out.extend(MAGIC);
    out.extend(op.schema.to_be_bytes());
    uuid(&mut out,op.scope.library);
    uuid(&mut out,op.scope.epoch);
    key(&mut out,op.id);
    out.push(op.delivery.len() as u8);
    for (origin,seq) in &op.delivery {uuid(&mut out,*origin);n(&mut out,*seq);}
    match &op.event {
        Event::RunStarted{profile,run,kind,space}=>{
            out.push(1);uuid(&mut out,*profile);uuid(&mut out,*run);
            out.push(match kind {RunKind::Initial=>0,RunKind::Reread=>1});
            uuid(&mut out,space.edition);out.extend(space.resource_hash);n(&mut out,space.byte_len);
        }
        Event::PositionRecorded{run_start,session,byte_offset,kind,supersedes}=>{
            out.push(2);key(&mut out,*run_start);uuid(&mut out,*session);n(&mut out,*byte_offset);
            out.push(match kind {PositionKind::Opened=>0,PositionKind::Active=>1});
            optional(&mut out,*supersedes);
        }
        Event::TraversalRecorded{run_start,session,interval,supersedes}=>{
            out.push(3);key(&mut out,*run_start);uuid(&mut out,*session);
            n(&mut out,interval.start);n(&mut out,interval.end);optional(&mut out,*supersedes);
        }
        Event::ResumeChosen{run_start,policy,candidates,selected,supersedes_choices}=>{
            out.push(4);key(&mut out,*run_start);out.extend(policy.to_be_bytes());
            keys(&mut out,candidates);key(&mut out,*selected);keys(&mut out,supersedes_choices);
        }
        Event::SharedResumeChosen{policy,runs,candidates,local_choices,selected,supersedes_choices}=>{
            out.push(5);out.extend(policy.to_be_bytes());
            keys(&mut out,runs);keys(&mut out,candidates);keys(&mut out,local_choices);
            key(&mut out,*selected);keys(&mut out,supersedes_choices);
        }
    }
    if out.len()>MAX_OPERATION_BYTES{return Err(CodecError::Capacity);}
    Ok(out)
}

struct Reader<'a>{rest:&'a [u8]}
impl Reader<'_>{
    fn take<const N:usize>(&mut self)->Result<[u8;N],CodecError>{
        let (head,tail)=self.rest.split_at_checked(N).ok_or(CodecError::Truncated)?;
        self.rest=tail;
        Ok(head.try_into().expect("fixed length"))
    }
    fn byte(&mut self)->Result<u8,CodecError>{Ok(self.take::<1>()?[0])}
    fn u16(&mut self)->Result<u16,CodecError>{Ok(u16::from_be_bytes(self.take()?))}
    fn u64(&mut self)->Result<u64,CodecError>{Ok(u64::from_be_bytes(self.take()?))}
    fn uuid(&mut self)->Result<Uuid,CodecError>{Ok(Uuid::from_bytes(self.take()?))}
    fn key(&mut self)->Result<OpId,CodecError>{Ok(OpId{origin:self.uuid()?,seq:self.u64()?})}
    fn optional(&mut self)->Result<Option<OpId>,CodecError>{
        match self.byte()? {0=>Ok(None),1=>Ok(Some(self.key()?)),_=>Err(CodecError::NonCanonical)}
    }
    fn count(&mut self,max:usize)->Result<usize,CodecError>{
        let count=self.byte()? as usize;
        if count>max{return Err(CodecError::Capacity);}
        Ok(count)
    }
    fn keys(&mut self)->Result<BTreeSet<OpId>,CodecError>{
        let count=self.count(MAX_CHOICE_REFERENCES)?;
        let mut set=BTreeSet::new();
        for _ in 0..count {
            let id=self.key()?;
            if set.last().is_some_and(|last|*last>=id){return Err(CodecError::NonCanonical);}
            set.insert(id);
        }
        Ok(set)
    }
    fn delivery(&mut self)->Result<BTreeMap<Uuid,u64>,CodecError>{
        let count=self.count(MAX_DELIVERY_ORIGINS)?;
        let mut map=BTreeMap::new();
        for _ in 0..count {
            let origin=self.uuid()?;
            if map.last_key_value().is_some_and(|(last,_)|*last>=origin){return Err(CodecError::NonCanonical);}
            map.insert(origin,self.u64()?);
        }
        Ok(map)
    }
    fn event(&mut self)->Result<Event,CodecError>{
        Ok(match self.byte()? {
            1=>{
                let profile=self.uuid()?;let run=self.uuid()?;
                let kind=match self.byte()?{0=>RunKind::Initial,1=>RunKind::Reread,_=>return Err(CodecError::NonCanonical)};
                Event::RunStarted{profile,run,kind,space:TextSpace{
                    edition:self.uuid()?,resource_hash:self.take()?,byte_len:self.u64()?}}
            }
            2=>{
                let run_start=self.key()?;let session=self.uuid()?;let byte_offset=self.u64()?;
                let kind=match self.byte()?{0=>PositionKind::Opened,1=>PositionKind::Active,_=>return Err(CodecError::NonCanonical)};
                Event::PositionRecorded{run_start,session,byte_offset,kind,supersedes:self.optional()?}
            }
            3=>Event::TraversalRecorded{run_start:self.key()?,session:self.uuid()?,
                interval:Interval{start:self.u64()?,end:self.u64()?},supersedes:self.optional()?},
            4=>Event::ResumeChosen{run_start:self.key()?,policy:self.u16()?,
                candidates:self.keys()?,selected:self.key()?,supersedes_choices:self.keys()?},
            5=>Event::SharedResumeChosen{policy:self.u16()?,runs:self.keys()?,
                candidates:self.keys()?,local_choices:self.keys()?,selected:self.key()?,supersedes_choices:self.keys()?},
            _=>return Err(CodecError::NonCanonical),
        })
    }
}

/// Strict single-record decoding. Bounds are checked before allocations,
/// duplicate or unsorted entries are rejected (never silently normalized).
/// Missing historical facts and semantic validity are handled by replay.
pub fn decode_operation(scope:Scope,bytes:&[u8])->Result<Operation,CodecError>{
    if bytes.len()>MAX_OPERATION_BYTES{return Err(CodecError::Capacity);}
    let mut r=Reader{rest:bytes};
    if &r.take::<4>()?!=MAGIC{return Err(CodecError::Format);}
    let schema=r.u16()?;
    let encoded_scope=Scope{library:r.uuid()?,epoch:r.uuid()?};
    let id=r.key()?;
    if schema!=OP_SCHEMA{return Err(ReplayError::Unsupported{id,version:schema}.into());}
    if encoded_scope!=scope{return Err(ReplayError::ForeignScope(id).into());}
    let op=Operation{scope:encoded_scope,id,schema,delivery:r.delivery()?,event:r.event()?};
    if !r.rest.is_empty(){return Err(CodecError::Trailing);}
    validate(scope,&op)?;
    Ok(op)
}
