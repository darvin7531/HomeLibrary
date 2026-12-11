//! Explicit typed media progress over verified file identity and enrollment.
use super::{Library,enrollment::ledger_error};
use crate::{Error,Result,local_media::{EbookCheckpoint,PdfCheckpoint}, media_bookmark::{MediaBookmark,MediaCoordinate,MediaPosition,BookmarkReceipt,BOOKMARK_PAGE_LIMIT},
 replication::{EnrollmentAnchor,DeviceId},storage::{media_bookmark::BookmarkStore,local_media::LocalIndex,media::MediaStore}};
use ed25519_dalek::{SigningKey,Signer,VerifyingKey,Signature};
use uuid::Uuid;
fn bad(s:&str)->Error{Error::Invalid(format!("media bookmark: {s}"))}
impl Library{
 fn verify_media_bookmark(&self,anchor:&EnrollmentAnchor,p:&MediaBookmark)->Result<()>{
  let profile=Uuid::parse_str(&self.identity()?.profile_id).map_err(|_|bad("profile UUID"))?;
  if p.scope!=anchor.scope()||p.authority!=anchor.authority()||p.profile!=profile{return Err(bad("foreign scope/profile"));}
  let ledger=self.enrollment_ledger(anchor.clone())?;
  let member=ledger.members().map_err(ledger_error)?.into_iter().find(|e|e.context.device==p.author).ok_or_else(||bad("unknown author"))?;
  VerifyingKey::from_bytes(&member.context.device_key).map_err(|_|bad("author key"))?
   .verify_strict(&p.message()?,&Signature::from_bytes(&p.signature)).map_err(|_|bad("signature"))?;
  let (creation,_,_)=self.asset_creation(anchor,p.edition)?;
  if creation!=p.creation{return Err(bad("edition creation mismatch"));}
  // Metadata may arrive before the immutable manifest. Keep signed evidence
  // but do not expose it for application until the actual manifest matches.
  if self.root.join("media/manifests").join(p.edition.to_string()).try_exists()?{
   let m=self.asset_manifest(anchor.clone(),p.edition)?;
   if m.creation!=p.creation||m.hash!=p.hash||m.format!=p.format{return Err(bad("asset mismatch"));}
  }
  Ok(())
 }
 fn local_media_position(&self,anchor:&EnrollmentAnchor,id:Uuid,space:MediaCoordinate)->Result<MediaPosition>{
  let m=self.asset_manifest(anchor.clone(),id)?;
  space.validate(m.format)?;
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let index=LocalIndex::open(&self.root)?;let item=index.get(id)?;
  if item.hash!=m.hash||item.format!=m.format||item.bytes!=m.size{return Err(bad("local file identity mismatch"));}
  MediaStore::open(&self.root,self.disk_policy)?.verified_local(&item.hash,item.bytes)?;
  let p=match space{
   MediaCoordinate::Ebook{fingerprint,text_len,..}=>{
    let p=index.ebook_checkpoint(id,fingerprint,text_len)?;
    MediaPosition{coordinate:MediaCoordinate::Ebook{fingerprint,text_len,byte_offset:p.byte_offset},revision:p.revision}
   }
   MediaCoordinate::Pdf{pages,..}=>{
    let p=index.pdf_checkpoint(id,pages)?;
    MediaPosition{coordinate:MediaCoordinate::Pdf{page:p.page,pages},revision:p.revision}
   }
   MediaCoordinate::Audio{..}=>MediaPosition{coordinate:MediaCoordinate::Audio{position_ms:item.position_ms},revision:item.revision},
  };
  p.coordinate.validate(m.format)?;Ok(p)
 }
 /// Trusted native caller supplies the verified coordinate space (parser
 /// fingerprint/page count). Read actual local checkpoint, not a UI offset.
 pub fn media_position(&self,anchor:EnrollmentAnchor,id:Uuid,space:MediaCoordinate)->Result<MediaPosition>{
  self.local_media_position(&anchor,id,space)
 }
 pub fn publish_media_bookmark(&self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,id:Uuid,observed:MediaPosition)->Result<MediaBookmark>{
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|bad("local origin"))?;
  if !self.enrollment_members(anchor.clone())?.iter().any(|e|e.context.device==device&&e.context.origin==local&&e.context.device_key==key.verifying_key().to_bytes()){return Err(bad("not local enrolled signer"));}
  let position=self.local_media_position(&anchor,id,observed.coordinate)?;
  if position!=observed{return Err(bad("local checkpoint changed; review again"));}
  let m=self.asset_manifest(anchor.clone(),id)?;
  let profile=Uuid::parse_str(&self.identity()?.profile_id).map_err(|_|bad("profile UUID"))?;
  let mut p=MediaBookmark{scope:anchor.scope(),authority:anchor.authority(),profile,author:device,edition:id,creation:m.creation,hash:m.hash,format:m.format,position,signature:[0;64]};
  p.signature=key.sign(&p.message()?).to_bytes();
  self.verify_media_bookmark(&anchor,&p)?;
  let mut store=BookmarkStore::open(&self.root,true)?.ok_or_else(||bad("store unavailable"))?;
  if let Some(old)=store.get(device,id)?{
   self.verify_media_bookmark(&anchor,&old)?;
   if old.position.revision>p.position.revision{return Err(bad("local checkpoint revision regressed"));}
  }
  store.put(&[p])?;Ok(p)
 }
 /// Direct exchange: the authenticated peer can send only its own heads.
 /// Signature, visible edition, and immutable context are checked on write.
 pub fn receive_media_bookmarks(&self,anchor:EnrollmentAnchor,author:DeviceId,packets:&[MediaBookmark])->Result<BookmarkReceipt>{
  if packets.is_empty()||packets.len()>BOOKMARK_PAGE_LIMIT{return Err(bad("batch size"));}
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|bad("local origin"))?;
  let members=self.enrollment_members(anchor.clone())?;
  if !members.iter().any(|m|m.context.device==author&&m.context.origin!=local){return Err(bad("unknown or local author"));}
  let mut last=Uuid::nil();
  for p in packets{
   if p.author!=author||p.edition<=last{return Err(bad("batch author/order"));}
   self.verify_media_bookmark(&anchor,p)?;last=p.edition;
  }
  let mut store=BookmarkStore::open(&self.root,true)?.ok_or_else(||bad("store unavailable"))?;
  for p in packets{if let Some(old)=store.get(author,p.edition)?{self.verify_media_bookmark(&anchor,&old)?;}}
  store.put(packets)
 }
 pub fn media_bookmark_page(&self,anchor:EnrollmentAnchor,author:DeviceId,after:Uuid,limit:usize)->Result<Vec<MediaBookmark>>{
  if !(1..=BOOKMARK_PAGE_LIMIT).contains(&limit){return Err(bad("page limit"));}
  self.enrollment_members(anchor.clone())?;
  let Some(store)=BookmarkStore::open(&self.root,false)?else{return Ok(Vec::new());};
  let page=store.page(author,after,limit)?;
  for p in &page{self.verify_media_bookmark(&anchor,p)?;}Ok(page)
 }
 pub fn media_bookmarks(&self,anchor:EnrollmentAnchor,id:Uuid,space:MediaCoordinate)->Result<Vec<MediaBookmark>>{
  self.local_media_position(&anchor,id,space)?;
  let members=self.enrollment_members(anchor.clone())?;
  let Some(store)=BookmarkStore::open(&self.root,false)?else{return Ok(Vec::new());};
  let mut out=Vec::new();
  for member in members{
   if let Some(p)=store.get(member.context.device,id)?{
    self.verify_media_bookmark(&anchor,&p)?;
    // Different EPUB extraction versions or PDF page counts are not
    // convertible. Surface only compatible coordinates.
    if p.position.coordinate.same_space(space){out.push(p);}
   }
  }
  Ok(out)
 }
 /// Explicit local choice; native caller checks actual ebook UTF-8 or audio
 /// duration before calling. The selected signed head and CAS revision
 /// are rechecked under the single owner, never applied on receive.
 pub fn apply_media_bookmark(&self,anchor:EnrollmentAnchor,id:Uuid,selected:MediaBookmark,observed:MediaPosition)->Result<MediaPosition>{
  if selected.edition!=id||!selected.position.coordinate.same_space(observed.coordinate){return Err(bad("selection coordinate space"));}
  if !self.media_bookmarks(anchor.clone(),id,observed.coordinate)?.contains(&selected){return Err(bad("bookmark changed; review again"));}
  if self.local_media_position(&anchor,id,observed.coordinate)?!=observed{return Err(bad("local checkpoint changed; review again"));}
  let index=LocalIndex::open(&self.root)?;
  let revision=match selected.position.coordinate{
   MediaCoordinate::Ebook{fingerprint,text_len,byte_offset}=>index.save_ebook(id,EbookCheckpoint{fingerprint,text_len,byte_offset,revision:observed.revision})?.revision,
   MediaCoordinate::Pdf{page,pages}=>index.save_pdf(id,PdfCheckpoint{page,pages,revision:observed.revision})?.revision,
   MediaCoordinate::Audio{position_ms}=>index.checkpoint(id,position_ms,observed.revision)?.revision,
  };
  Ok(MediaPosition{coordinate:selected.position.coordinate,revision})
 }
}
