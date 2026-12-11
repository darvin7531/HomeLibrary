//! Explicit cross-device TXT bookmarks over the signed history journal.
//! They are positions, not coverage or a claim that the text was read.
//! Each enrolled origin has its own deterministic initial run/session.
//! Applying a remote bookmark is always an explicit local CAS operation.
use super::{Library,enrollment::ledger_error};
use crate::{Error,Result,Checkpoint,history::{Event,LocalHistoryCommand,OpId,PositionKind,RunKind,TextSpace},
 mixed_journal::{MixedOperation,MixedReplay,decode_mixed},replication::{DeviceId,EnrollmentAnchor,EnrollmentEvidence},
 media::MediaFormat};
use ed25519_dalek::SigningKey;
use sha2::{Digest,Sha256};
use uuid::Uuid;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct TxtBookmark{pub device:DeviceId,pub operation:OpId,pub byte_offset:u64}

fn id_for(edition:Uuid,origin:Uuid,tag:&[u8],extra:&[u8])->Uuid{
 let mut h=Sha256::new();h.update(b"HomeLibrary/shared-txt-bookmark/v1\0");h.update(tag);
 h.update(edition.as_bytes());h.update(origin.as_bytes());h.update(extra);
 let mut bytes=[0;16];bytes.copy_from_slice(&h.finalize()[..16]);bytes[6]=(bytes[6]&15)|0x80;bytes[8]=(bytes[8]&63)|0x80;Uuid::from_bytes(bytes)
}
fn invalid(s:&str)->Error{Error::Invalid(s.into())}
struct Context{space:TextSpace,profile:Uuid,text:String,state:MixedReplay,members:Vec<EnrollmentEvidence>}
impl Library{
 fn bookmark_context(&self,anchor:&EnrollmentAnchor,edition:Uuid)->Result<Context>{
  let m=self.asset_manifest(anchor.clone(),edition)?;
  if m.format!=MediaFormat::Txt{return Err(invalid("TXT bookmark requires a published TXT"));}
  let book=self.db.get(&edition.to_string())?;
  let text=self.cas.read_text(&book.hash,book.bytes)?;
  let hash:[u8;32]=Sha256::digest(text.as_bytes()).into();
  if hash!=m.hash||text.len() as u64!=m.size{return Err(invalid("physical TXT differs from signed asset"));}
  let state=self.mixed_replay(anchor.scope())?;
  if !state.is_complete(){return Err(invalid("shared journal incomplete; synchronize before reviewing bookmarks"));}
  let profile=Uuid::parse_str(&self.identity()?.profile_id).map_err(|_|invalid("invalid local profile"))?;
  let members=self.enrollment_members(anchor.clone())?;
  Ok(Context{space:TextSpace{edition,resource_hash:hash,byte_len:m.size},profile,text,state,members})
 }
 // Recheck the exact canonical accepted fact against independently verified
 // signed evidence. An unsigned local reference fact cannot become a bookmark.
 fn bookmark_proof(&self,anchor:&EnrollmentAnchor,op:&MixedOperation,device:DeviceId)->Result<()>{
  let id=op.id();let ledger=self.enrollment_ledger(anchor.clone())?;
  let page=ledger.signed_page(id.origin,id.seq-1,1).map_err(ledger_error)?;
  let proof=page.first().ok_or_else(||invalid("bookmark signature missing"))?;
  let decoded=decode_mixed(anchor.scope(),&proof.record).map_err(|e|Error::Integrity(e.to_string()))?;
  if proof.author!=device||&decoded!=op{return Err(invalid("bookmark signature binding mismatch"));}Ok(())
 }
 fn device_bookmark(&self,anchor:&EnrollmentAnchor,c:&Context,member:&EnrollmentEvidence)->Result<(Option<OpId>,Option<TxtBookmark>)>{
  let origin=member.context.origin;let device=member.context.device;
  let run=id_for(c.space.edition,origin,b"run",b"");
  let session=id_for(c.space.edition,origin,b"session",b"");
  let mut start=None;let mut latest:Option<TxtBookmark>=None;
  for op in c.state.accepted().values(){
   let MixedOperation::History(h)=op else{continue};
   if h.id.origin!=origin{continue;}
   match &h.event{
    Event::RunStarted{run:r,profile,kind,space} if *r==run=>{
     if start.is_some()||*profile!=c.profile||*kind!=RunKind::Initial||space!=&c.space{return Err(invalid("bookmark run collision"));}
     self.bookmark_proof(anchor,op,device)?;start=Some(h.id);
    }
    Event::PositionRecorded{run_start,session:s,byte_offset,kind,supersedes} if Some(*run_start)==start&&*s==session=>{
     if *kind!=PositionKind::Active||*supersedes!=latest.map(|v|v.operation)||!usize::try_from(*byte_offset).ok().is_some_and(|o|c.text.is_char_boundary(o)){
      return Err(invalid("invalid bookmark lineage or UTF-8 coordinate"));
     }
     self.bookmark_proof(anchor,op,device)?;
     latest=Some(TxtBookmark{device,operation:h.id,byte_offset:*byte_offset});
    }
    _=>{}
   }
  }
  Ok((start,latest))
 }
 /// Publish the actual saved local checkpoint. Repeated publication of
 /// the same position is a no-op; backward seeks are valid observations.
 pub fn publish_txt_bookmark(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,edition:Uuid)->Result<TxtBookmark>{
  let c=self.bookmark_context(&anchor,edition)?;
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|invalid("invalid local origin"))?;
  let member=c.members.iter().find(|e|e.context.device==device&&e.context.origin==local&&e.context.device_key==key.verifying_key().to_bytes()).ok_or_else(||invalid("not enrolled local signer"))?;
  let (start,latest)=self.device_bookmark(&anchor,&c,member)?;
  let checkpoint=self.resume(&edition.to_string())?;
  let offset=u64::try_from(checkpoint.byte_offset).map_err(|_|invalid("negative checkpoint"))?;
  if !usize::try_from(offset).ok().is_some_and(|o|c.text.is_char_boundary(o)){return Err(invalid("invalid saved UTF-8 coordinate"));}
  if let Some(old)=latest.filter(|old|old.byte_offset==offset){return Ok(old);}
  let run_start=if let Some(start)=start{start}else{
   let command=LocalHistoryCommand::Record(Event::RunStarted{profile:c.profile,run:id_for(edition,local,b"run",b""),kind:RunKind::Initial,space:c.space.clone()});
   let proof=self.append_signed_history(anchor.clone(),device,key,id_for(edition,local,b"run-request",b""),&command)?;
   decode_mixed(anchor.scope(),&proof.record).map_err(|e|Error::Integrity(e.to_string()))?.id()
  };
  let command=LocalHistoryCommand::Record(Event::PositionRecorded{run_start,session:id_for(edition,local,b"session",b""),byte_offset:offset,kind:PositionKind::Active,supersedes:latest.map(|v|v.operation)});
  // Revision is local, immutable for this checkpoint. Include predecessor
  // to make the intent unambiguous if a restored local snapshot is stale.
  let mut extra=checkpoint.revision.to_be_bytes().to_vec();
  extra.extend_from_slice(&latest.map_or(0,|v|v.operation.seq).to_be_bytes());
  extra.extend_from_slice(&offset.to_be_bytes());
  let proof=self.append_signed_history(anchor.clone(),device,key,id_for(edition,local,b"position-request",&extra),&command)?;
  let operation=decode_mixed(anchor.scope(),&proof.record).map_err(|e|Error::Integrity(e.to_string()))?.id();
  Ok(TxtBookmark{device,operation,byte_offset:offset})
 }
 pub fn txt_bookmarks(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<Vec<TxtBookmark>>{
  let c=self.bookmark_context(&anchor,edition)?;
  let mut out=Vec::new();
  for m in &c.members{if let (_,Some(b))=self.device_bookmark(&anchor,&c,m)?{out.push(b);}}
  Ok(out)
 }
 /// The selected exact current device head must still exist. Never infer
 /// the newest global position from wall clock, UUID, or largest offset.
 pub fn apply_txt_bookmark(&mut self,anchor:EnrollmentAnchor,edition:Uuid,selected:TxtBookmark,expected_revision:i64)->Result<Checkpoint>{
  if !self.txt_bookmarks(anchor,edition)?.contains(&selected){return Err(invalid("bookmark changed; review again"));}
  let offset=i64::try_from(selected.byte_offset).map_err(|_|invalid("bookmark offset"))?;
  self.save_checkpoint(&edition.to_string(),offset,expected_revision)
 }
}
