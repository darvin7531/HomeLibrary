//! Native private bundle, public offline codes only through IPC.
use super::{Desktop,CommandResult,blocking,handle,err};
use homelibrary_core::{RuntimeHandle,pairing::{self,Offer,Request}};
use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;
use std::{fs::{self,File},io::{Read,Write},os::unix::fs::PermissionsExt,path::{Path,PathBuf}};
use tauri::{AppHandle,Manager};
use uuid::Uuid;
const BUNDLE:usize=321;
struct Local{owner:Option<[u8;32]>,seed:[u8;32],request:Request}
impl Drop for Local{fn drop(&mut self){self.seed.fill(0);if let Some(seed)=&mut self.owner{seed.fill(0);}}}
#[derive(Serialize)]
pub(super) struct PairingStatus{role:String,ready:bool,offer:String,offer_fingerprint:String,request:String,request_fingerprint:String}
fn path(app:&AppHandle)->CommandResult<PathBuf>{Ok(crate::backup_file::credential_root(app)?.join("pairing-v1.private"))}
fn encode(b:&[u8])->String{URL_SAFE_NO_PAD.encode(b)}
fn decode(s:&str,max:usize)->CommandResult<Vec<u8>>{
 if s.len()>max*2{return Err("pairing code too large".into());}
 let b=URL_SAFE_NO_PAD.decode(s.trim()).map_err(err)?;if b.len()>max{return Err("pairing packet too large".into());}Ok(b)
}
fn review(bytes:&[u8],expected:&str)->CommandResult<()>{
 if pairing::fingerprint(bytes)!=expected.trim().to_ascii_lowercase(){return Err("Fingerprint mismatch; compare with the other device".into());}Ok(())
}
fn load(p:&Path)->CommandResult<Option<Local>>{
 let m=match fs::symlink_metadata(p){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(err(e))};
 if !m.is_file()||m.permissions().mode()&0o077!=0||m.len()!=BUNDLE as u64{return Err("invalid private pairing bundle permissions or size".into());}
 let mut file=File::open(p).map_err(err)?;let mut raw=[0;BUNDLE];file.read_exact(&mut raw).map_err(err)?;
 let parsed=(||{
  let owner=match raw[0]{0=>None,1=>Some(raw[1..33].try_into().map_err(err)?),_=>return Err("invalid pairing bundle role".into())};
  let seed=raw[33..65].try_into().map_err(err)?;let request=Request::decode(&raw[65..]).map_err(err)?;
  if !request.owns(&seed){return Err("pairing device key mismatch".into());}
  if let Some(key)=&owner{request.approve(key).map_err(err)?;}
  Ok(Local{owner,seed,request})
 })();raw.fill(0);parsed.map(Some)
}
fn save(p:&Path,local:&Local)->CommandResult<()>{
 let parent=p.parent().ok_or("missing app data path")?;
 fs::create_dir_all(parent).map_err(err)?;
 let mut t=tempfile::NamedTempFile::new_in(parent).map_err(err)?;
 t.as_file().set_permissions(fs::Permissions::from_mode(0o600)).map_err(err)?;
 t.write_all(&[u8::from(local.owner.is_some())]).map_err(err)?;
 t.write_all(local.owner.as_ref().unwrap_or(&[0;32])).map_err(err)?;
 t.write_all(&local.seed).map_err(err)?;t.write_all(&local.request.encode()).map_err(err)?;
 t.as_file().sync_all().map_err(err)?;
 t.persist_noclobber(p).map_err(err)?;File::open(parent).map_err(err)?.sync_all().map_err(err)?;Ok(())
}
fn status(h:&RuntimeHandle,local:&Local)->CommandResult<PairingStatus>{
 let r=&local.request;let offer=r.offer.encode();let request=r.encode();
 let ready=h.enrollment_members(r.offer.anchor().map_err(err)?).map_err(err)?.wait().is_ok_and(|members|members.iter().any(|e|e.context==r.context));
 Ok(PairingStatus{role:if local.owner.is_some(){"owner"}else{"guest"}.into(),ready,offer:encode(&offer),offer_fingerprint:pairing::fingerprint(&offer),request:encode(&request),request_fingerprint:pairing::fingerprint(&request)})
}
fn require_idle(app:&AppHandle)->CommandResult<()>{
 if app.state::<Desktop>().progress.active(){return Err("Disable automatic progress publication before changing pairing".into());}
 let state=app.state::<Desktop>();let n=state.network.lock().map_err(|_|"network state unavailable")?;
 if n.configured(){return Err("Stop network services before changing pairing".into());}Ok(())
}
#[tauri::command]
pub(super) async fn pairing_status(app:AppHandle)->CommandResult<Option<PairingStatus>>{
 let h=handle(&app);blocking(move||load(&path(&app)?)?.map(|l|status(&h,&l)).transpose()).await
}
#[tauri::command]
pub(super) async fn pairing_owner(app:AppHandle)->CommandResult<PairingStatus>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  require_idle(&app)?;let p=path(&app)?;
  let l=if let Some(l)=load(&p)?{if l.owner.is_none(){return Err("guest configuration exists".into());}l}else{
   let identity=h.identity().map_err(err)?.wait().map_err(err)?;
   let scope=h.init_history().map_err(err)?.wait().map_err(err)?;
   if !h.mixed_records(scope).map_err(err)?.wait().map_err(err)?.is_empty(){return Err("Existing journal requires explicit migration before owner setup".into());}
   let owner=pairing::random_seed().map_err(err)?;let seed=pairing::random_seed().map_err(err)?;
   let offer=Offer::new(scope,Uuid::parse_str(&identity.profile_id).map_err(err)?,&owner).map_err(err)?;
   let request=Request::new(offer,Uuid::parse_str(&identity.origin_id).map_err(err)?,&seed).map_err(err)?;
   let l=Local{owner:Some(owner),seed,request};save(&p,&l)?;l
  };
  let anchor=l.request.offer.anchor().map_err(err)?;
  if h.enrollment_members(anchor.clone()).map_err(err)?.wait().is_err(){h.initialize_enrollment(anchor).map_err(err)?.wait().map_err(err)?;}
  pairing::commit_request(&h,&l.request,l.owner.as_ref().ok_or("not owner")?).map_err(err)?;
  status(&h,&l)
 }).await
}
#[tauri::command]
pub(super) async fn pairing_guest(app:AppHandle,offer:String,fingerprint:String)->CommandResult<PairingStatus>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  require_idle(&app)?;let p=path(&app)?;
  let raw=decode(&offer,96)?;review(&raw,&fingerprint)?;let offer=Offer::decode(&raw).map_err(err)?;
  if let Some(l)=load(&p)?{
   if l.owner.is_some()||l.request.offer!=offer{return Err("different local pairing configuration already exists".into());}
   return status(&h,&l);
  }
  let i=h.identity().map_err(err)?.wait().map_err(err)?;let seed=pairing::random_seed().map_err(err)?;
  let request=Request::new(offer,Uuid::parse_str(&i.origin_id).map_err(err)?,&seed).map_err(err)?;
  let l=Local{owner:None,seed,request};save(&p,&l)?;status(&h,&l)
 }).await
}
#[tauri::command]
pub(super) async fn pairing_approve(app:AppHandle,request:String,fingerprint:String)->CommandResult<String>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  require_idle(&app)?;let l=load(&path(&app)?)?.ok_or("create owner first")?;
  let seed=l.owner.as_ref().ok_or("only owner can approve")?;
  let raw=decode(&request,256)?;review(&raw,&fingerprint)?;let guest=Request::decode(&raw).map_err(err)?;
  if guest.offer!=l.request.offer||guest.context.origin==l.request.context.origin||guest.context.device==l.request.context.device{return Err("foreign or self request".into());}
  let anchor=l.request.offer.anchor().map_err(err)?;
  let roster=h.enrollment_members(anchor).map_err(err)?.wait().map_err(err)?;
  let own=roster.iter().find(|e|e.context==l.request.context).ok_or("owner not enrolled")?;
  // Validate complete grant before committing candidate, including collisions.
  let candidate=guest.approve(seed).map_err(err)?;
  let grant=pairing::grant(l.request.offer,own,&candidate,seed).map_err(err)?;
  pairing::commit_request(&h,&guest,seed).map_err(err)?;Ok(encode(&grant))
 }).await
}
#[tauri::command]
pub(super) async fn pairing_join(app:AppHandle,grant:String)->CommandResult<PairingStatus>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  require_idle(&app)?;let l=load(&path(&app)?)?.ok_or("create guest request first")?;
  if l.owner.is_some(){return Err("owner cannot join as guest".into());}
  let plan=pairing::read_grant(&decode(&grant,608)?,&l.request).map_err(err)?;
  h.join_shared_library(l.request.offer.anchor().map_err(err)?,plan).map_err(err)?.wait().map_err(err)?;status(&h,&l)
 }).await
}
#[tauri::command]
pub(super) async fn pairing_connect(app:AppHandle)->CommandResult<()>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  let l=load(&path(&app)?)?.ok_or("create pairing credentials first")?;
  state.network.lock().map_err(|_|"network state unavailable")?.configure(h,l.request.offer.anchor().map_err(err)?,l.request.context.device,&l.seed)?;
  Ok(())
 }).await
}

#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::history::Scope;
 #[test]fn private_bundle_roundtrip_and_no_overwrite(){
  let d=tempfile::tempdir().unwrap();let p=d.path().join("pairing.private");
  let offer=Offer::new(Scope{library:Uuid::new_v4(),epoch:Uuid::new_v4()},Uuid::new_v4(),&[1;32]).unwrap();
  let req=Request::new(offer,Uuid::new_v4(),&[2;32]).unwrap();
  let l=Local{owner:Some([1;32]),seed:[2;32],request:req};
  save(&p,&l).unwrap();assert_eq!(fs::metadata(&p).unwrap().permissions().mode()&0o777,0o600);
  let reread=load(&p).unwrap().unwrap();assert_eq!(reread.request.encode(),req.encode());
  assert!(save(&p,&l).is_err());
  fs::set_permissions(&p,fs::Permissions::from_mode(0o644)).unwrap();assert!(load(&p).is_err());
  assert!(review(&offer.encode(),&pairing::fingerprint(&offer.encode())).is_ok());
  assert!(review(&offer.encode(),&"0".repeat(64)).is_err());
 }
}


#[derive(Serialize)]
pub(super) struct SharedEntry{edition:String,title:String,author:String,format:Option<String>,bytes:Option<u64>,available:bool,local:bool,metadata_conflict:bool}
#[derive(Serialize)]
pub(super) struct SharedPage{items:Vec<SharedEntry>,next:Option<String>}
#[tauri::command]
pub(super) async fn shared_publish(app:AppHandle,id:String)->CommandResult<()>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  // Materialize an archive-backed edition before signing/advertising it.
  // Recovery is missing-only, and never removes a published CAS object.
  for kind in [homelibrary_core::archive::ArchiveReadKind::Audio,homelibrary_core::archive::ArchiveReadKind::Ebook,homelibrary_core::archive::ArchiveReadKind::Pdf]{
   if crate::archive_import::recover(&h,id,kind)?{break;}
  }
  h.publish_local_media(l.request.offer.anchor().map_err(err)?,l.request.context.device,l.seed,id).map_err(err)?.wait().map_err(err)?;
  Ok(())
 }).await
}
#[tauri::command]
pub(super) async fn shared_catalog(app:AppHandle,after:Option<String>)->CommandResult<SharedPage>{
 let h=handle(&app);blocking(move||{
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  let after=after.map(|s|Uuid::parse_str(&s).map_err(err)).transpose()?.unwrap_or(Uuid::nil());
  let p=h.shared_media_page(l.request.offer.anchor().map_err(err)?,after,32).map_err(err)?.wait().map_err(err)?;
  Ok(SharedPage{items:p.items.into_iter().map(|m|SharedEntry{edition:m.edition.to_string(),title:m.title,author:m.author,format:m.format.map(|f|f.extension().to_owned()),bytes:m.bytes,available:m.available,local:m.local,metadata_conflict:m.metadata_conflict}).collect(),next:p.next.map(|id|id.to_string())})
 }).await
}
#[tauri::command]
pub(super) async fn shared_attach(app:AppHandle,id:String)->CommandResult<super::MediaDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.attach_shared_media(l.request.offer.anchor().map_err(err)?,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}

// TXT retains its existing physical catalog and checkpoint APIs.
#[tauri::command]
pub(super) async fn shared_publish_txt(app:AppHandle,id:String)->CommandResult<()>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  h.publish_local_txt(l.request.offer.anchor().map_err(err)?,l.request.context.device,l.seed,id).map_err(err)?.wait().map_err(err)?;Ok(())
 }).await
}
#[tauri::command]
pub(super) async fn shared_attach_txt(app:AppHandle,id:String)->CommandResult<super::BookDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.attach_manifest_txt(l.request.offer.anchor().map_err(err)?,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[derive(Serialize,serde::Deserialize)]
pub(super) struct BookmarkDto{device:String,origin:String,seq:u64,byte_offset:u64}
impl From<homelibrary_core::TxtBookmark> for BookmarkDto{
 fn from(b:homelibrary_core::TxtBookmark)->Self{Self{device:b.device.0.to_string(),origin:b.operation.origin.to_string(),seq:b.operation.seq,byte_offset:b.byte_offset}}
}
#[tauri::command]
pub(super) async fn shared_txt_bookmarks(app:AppHandle,id:String)->CommandResult<Vec<BookmarkDto>>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.txt_bookmarks(l.request.offer.anchor().map_err(err)?,id).map_err(err)?.wait().map_err(err)?.into_iter().map(Into::into).collect())
 }).await
}
#[tauri::command]
pub(super) async fn shared_publish_bookmark(app:AppHandle,id:String)->CommandResult<BookmarkDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.publish_txt_bookmark(l.request.offer.anchor().map_err(err)?,l.request.context.device,l.seed,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
pub(super) async fn shared_apply_bookmark(app:AppHandle,id:String,bookmark:BookmarkDto,expected_revision:i64)->CommandResult<super::Position>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let l=load(&path(&app)?)?.ok_or("register this device first")?;
  let selected=homelibrary_core::TxtBookmark{device:homelibrary_core::replication::DeviceId(Uuid::parse_str(&bookmark.device).map_err(err)?),
   operation:homelibrary_core::history::OpId{origin:Uuid::parse_str(&bookmark.origin).map_err(err)?,seq:bookmark.seq},byte_offset:bookmark.byte_offset};
  Ok(h.apply_txt_bookmark(l.request.offer.anchor().map_err(err)?,id,selected,expected_revision).map_err(err)?.wait().map_err(err)?.into())
 }).await
}


use homelibrary_core::{media::MediaFormat,media_bookmark::{MediaBookmark,MediaCoordinate,MediaPosition}};
enum CheckedMedia{
 Ebook(crate::ebook_format::Ebook),
 Pdf(u32),
 Audio(u64),
}
impl CheckedMedia{
 fn space(&self)->MediaCoordinate{match self{
  Self::Ebook(d)=>MediaCoordinate::Ebook{fingerprint:d.fingerprint,text_len:d.text.len() as u64,byte_offset:0},
  Self::Pdf(pages)=>MediaCoordinate::Pdf{page:1,pages:*pages},
  Self::Audio(_)=>MediaCoordinate::Audio{position_ms:0},
 }}
 fn validate(&self,c:MediaCoordinate)->bool{
  if !self.space().same_space(c){return false;}
  match(self,c){
   (Self::Ebook(d),MediaCoordinate::Ebook{byte_offset,..})=>usize::try_from(byte_offset).is_ok_and(|o|d.text.is_char_boundary(o)),
   (Self::Pdf(pages),MediaCoordinate::Pdf{page,..})=>(1..=*pages).contains(&page),
   (Self::Audio(duration),MediaCoordinate::Audio{position_ms})=>position_ms<=*duration,
   _=>false,
  }
 }
}
fn checked_media(app:&AppHandle,h:&RuntimeHandle,id:Uuid,format:&str)->CommandResult<CheckedMedia>{
 let f=MediaFormat::from_extension(format).map_err(err)?;
 if f.is_ebook(){
  let (m,path)=crate::archive_import::ebook_source(h,id)?;
  Ok(CheckedMedia::Ebook(crate::ebook_format::read(&path,m.format,m.hash)?))
 }else if f==MediaFormat::Pdf{
  let (_,path)=crate::archive_import::pdf_source(h,id)?;
  Ok(CheckedMedia::Pdf(crate::pdf::platform_page_count(app,&path)?))
 }else if f.is_audio(){
  let (m,path)=crate::archive_import::audio_source(h,id)?;
  #[cfg(not(target_os="android"))]
  {Ok(CheckedMedia::Audio(crate::audio::bookmark_duration(m,&path)?))}
  #[cfg(target_os="android")]
  {let _=m;Ok(CheckedMedia::Audio(crate::audio::bookmark_duration(app,&path)?))}
 }else{Err("TXT uses its own bookmark path".into())}
}
#[derive(Serialize)]
pub(super) struct MediaBookmarkDto{device:String,revision:String,position:u64}
#[derive(Serialize)]
pub(super) struct MediaReview{revision:String,position:u64,extent:Option<u64>,bookmarks:Vec<MediaBookmarkDto>}
fn media_review(h:&RuntimeHandle,l:&Local,id:Uuid,checked:&CheckedMedia)->CommandResult<(MediaPosition,Vec<MediaBookmark>)>{
 let anchor=l.request.offer.anchor().map_err(err)?;
 let position=h.media_position(anchor.clone(),id,checked.space()).map_err(err)?.wait().map_err(err)?;
 if !checked.validate(position.coordinate){return Err("Saved position does not match verified media".into());}
 let bookmarks=h.media_bookmarks(anchor,id,checked.space()).map_err(err)?.wait().map_err(err)?;
 Ok((position,bookmarks.into_iter().filter(|p|checked.validate(p.position.coordinate)).collect()))
}
fn review_dto(checked:&CheckedMedia,p:MediaPosition,bookmarks:Vec<MediaBookmark>)->MediaReview{
 let extent=match checked{CheckedMedia::Ebook(d)=>Some(d.text.len() as u64),CheckedMedia::Pdf(n)=>Some(*n as u64),CheckedMedia::Audio(n)=>Some(*n)};
 MediaReview{revision:p.revision.to_string(),position:p.coordinate.position(),extent,
  bookmarks:bookmarks.into_iter().map(|b|MediaBookmarkDto{device:b.author.0.to_string(),revision:b.position.revision.to_string(),position:b.position.coordinate.position()}).collect()}
}
#[tauri::command]
pub(super) async fn shared_media_review(app:AppHandle,id:String,format:String)->CommandResult<MediaReview>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  #[cfg(not(target_os="android"))]
  let state=app.state::<Desktop>();
  #[cfg(not(target_os="android"))]
  let mut player=state.player.lock().map_err(|_|"audio state unavailable")?;
  #[cfg(not(target_os="android"))]
  if let Some(p)=player.as_mut().filter(|p|p.edition()==id){p.save(&h)?;}
  #[cfg(target_os="android")]
  let _serial=crate::audio::bookmark_guard(&app,id)?;
  let checked=checked_media(&app,&h,id,&format)?;let (p,heads)=media_review(&h,&l,id,&checked)?;
  Ok(review_dto(&checked,p,heads))
 }).await
}
#[tauri::command]
pub(super) async fn shared_media_publish_bookmark(app:AppHandle,id:String,format:String)->CommandResult<MediaReview>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  #[cfg(not(target_os="android"))]
  let state=app.state::<Desktop>();
  #[cfg(not(target_os="android"))]
  let mut player=state.player.lock().map_err(|_|"audio state unavailable")?;
  #[cfg(not(target_os="android"))]
  if let Some(p)=player.as_mut().filter(|p|p.edition()==id){p.save(&h)?;}
  #[cfg(target_os="android")]
  let _serial=crate::audio::bookmark_guard(&app,id)?;
  let checked=checked_media(&app,&h,id,&format)?;let (p,_)=media_review(&h,&l,id,&checked)?;
  h.publish_media_bookmark(l.request.offer.anchor().map_err(err)?,l.request.context.device,l.seed,id,p).map_err(err)?.wait().map_err(err)?;
  let (p,heads)=media_review(&h,&l,id,&checked)?;Ok(review_dto(&checked,p,heads))
 }).await
}
#[derive(serde::Deserialize)]
pub(super) struct MediaSelection{device:String,revision:String,position:u64,local_revision:String,local_position:u64}
#[tauri::command]
pub(super) async fn shared_media_apply_bookmark(app:AppHandle,id:String,format:String,selection:MediaSelection)->CommandResult<MediaReview>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  let state=app.state::<Desktop>();
  #[cfg(not(target_os="android"))]
  let player=state.player.lock().map_err(|_|"audio state unavailable")?;
  #[cfg(not(target_os="android"))]
  if player.as_ref().is_some_and(|p|p.edition()==id){return Err("Close the current audio player before applying a remote position".into());}
  #[cfg(target_os="android")]
  let _serial=crate::audio::bookmark_guard(&app,id)?;
  // The actual reader is closed before entering Devices. Native sessions
  // are locked as well to prevent a simultaneous reader open/save.
  let _ebook=state.ebook.lock().map_err(|_|"ebook state unavailable")?;
  let _pdf=state.pdf.lock().map_err(|_|"PDF state unavailable")?;
  let checked=checked_media(&app,&h,id,&format)?;let (p,heads)=media_review(&h,&l,id,&checked)?;
  let revision=selection.local_revision.parse::<u64>().map_err(err)?;
  if p.revision!=revision||p.coordinate.position()!=selection.local_position{return Err("Local position changed; refresh bookmarks".into());}
  let author=Uuid::parse_str(&selection.device).map_err(err)?;let rev=selection.revision.parse::<u64>().map_err(err)?;
  let selected=heads.iter().find(|b|b.author.0==author&&b.position.revision==rev&&b.position.coordinate.position()==selection.position).ok_or("Bookmark changed; refresh")?;
  let result=h.apply_media_bookmark(l.request.offer.anchor().map_err(err)?,id,*selected,p).map_err(err)?.wait().map_err(err)?;
  Ok(review_dto(&checked,result,heads))
 }).await
}

#[cfg(test)]
mod media_bookmark_tests{
 use super::*;
 #[test]fn native_coordinate_validation_rejects_split_character_wrong_extraction_and_duration(){
  let ebook=CheckedMedia::Ebook(crate::ebook_format::Ebook{text:"a🙂b".into(),chapters:Vec::new(),fingerprint:[9;32]});
  assert!(ebook.validate(MediaCoordinate::Ebook{fingerprint:[9;32],text_len:6,byte_offset:5}));
  assert!(!ebook.validate(MediaCoordinate::Ebook{fingerprint:[9;32],text_len:6,byte_offset:2}));
  assert!(!ebook.validate(MediaCoordinate::Ebook{fingerprint:[8;32],text_len:6,byte_offset:5}));
  assert!(CheckedMedia::Pdf(12).validate(MediaCoordinate::Pdf{page:4,pages:12}));
  assert!(!CheckedMedia::Pdf(12).validate(MediaCoordinate::Pdf{page:4,pages:13}));
  assert!(!CheckedMedia::Pdf(12).validate(MediaCoordinate::Pdf{page:13,pages:12}));
  assert!(CheckedMedia::Audio(2000).validate(MediaCoordinate::Audio{position_ms:2000}));
  assert!(!CheckedMedia::Audio(2000).validate(MediaCoordinate::Audio{position_ms:2001}));
 }
}


#[derive(Serialize)]
pub(super) struct SharedMetadataDto{token:String,titles:Vec<String>,authors:Vec<String>,descriptions:Vec<String>,conflicted:bool}
impl From<homelibrary_core::SharedMetadata> for SharedMetadataDto{
 fn from(m:homelibrary_core::SharedMetadata)->Self{
  let conflicted=m.conflicted();
  Self{token:encode(&m.token),titles:m.titles,authors:m.authors,descriptions:m.descriptions,conflicted}
 }
}
fn metadata_token(s:&str)->CommandResult<[u8;32]>{decode(s,32)?.try_into().map_err(|_|"Invalid metadata review token".into())}
#[tauri::command]
pub(super) async fn shared_metadata_review(app:AppHandle,id:String)->CommandResult<SharedMetadataDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.shared_metadata(l.request.offer.anchor().map_err(err)?,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[derive(serde::Deserialize)]
pub(super) struct SharedMetadataEdit{token:String,title:String,author:String,description:String}
#[tauri::command]
pub(super) async fn shared_metadata_save(app:AppHandle,id:String,edit:SharedMetadataEdit)->CommandResult<SharedMetadataDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  let token=metadata_token(&edit.token)?;
  let desired=homelibrary_core::local_media::MediaMetadata{title:edit.title,author:edit.author,description:edit.description,revision:0};
  Ok(h.patch_shared_metadata(l.request.offer.anchor().map_err(err)?,l.request.context.device,l.seed,id,token,desired).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
pub(super) async fn shared_metadata_apply(app:AppHandle,id:String,token:String,local_revision:u64)->CommandResult<super::MetadataDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;let l=load(&path(&app)?)?.ok_or("register this device first")?;
  Ok(h.apply_shared_metadata(l.request.offer.anchor().map_err(err)?,id,metadata_token(&token)?,local_revision).map_err(err)?.wait().map_err(err)?.into())
 }).await
}


/// Load and verify the existing private pairing, never exposing the seed to IPC.
pub(super) fn progress_credentials(app:&AppHandle,h:&RuntimeHandle)->CommandResult<crate::auto_progress::Credentials>{
 let l=load(&path(app)?)?.ok_or("register this device first")?;
 let anchor=l.request.offer.anchor().map_err(err)?;let device=l.request.context.device;
 homelibrary_core::lan::LanPeer::from_seed(h.clone(),anchor.clone(),device,&l.seed).map_err(err)?;
 Ok(crate::auto_progress::Credentials{anchor,device,seed:l.seed})
}
