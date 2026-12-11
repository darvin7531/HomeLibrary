//! Explicit local provisioning of an already enrolled node.
//! Credentials are picked natively, never serialized through IPC or persisted
//! by this shell. No automatic trust, discovery, or public default bind.
use super::{Desktop,CommandResult,blocking,handle,err};
use homelibrary_core::{history::Scope,replication::{EnrollmentAnchor,AuthorityId,DeviceId},
 lan::{LanPeer,LanClientTls,LanServerTls,LanEndpoint,LanListener,LanSyncTask}};
use serde::{Deserialize,Serialize};
use std::{fs::{self,File},io::Read,net::SocketAddr,os::unix::fs::PermissionsExt,path::Path,sync::Arc,time::Duration};
use tauri::{AppHandle,Manager};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Network{
 peer:Option<Arc<LanPeer>>,members:Vec<String>,device:Option<String>,
 listener:Option<LanListener>,task:Option<LanSyncTask>,
}
#[derive(Deserialize)]
#[cfg(not(target_os="android"))]
pub(super) struct TrustInput{library:String,epoch:String,authority:String,authority_key:String,device:String}
#[derive(Deserialize)]
#[cfg(not(target_os="android"))]
pub(super) struct EndpointInput{address:String,name:String,device:String,interval_seconds:u64,download_assets:bool,#[serde(default)] download_bookmarks:bool,#[serde(default)] auto_attach:bool}
#[derive(Serialize)]
pub(super) struct NetworkStatus{
 configured:bool,device:Option<String>,members:Vec<String>,
 listening:bool,listen_address:Option<String>,handled:u64,listener_failed:u64,listener_error:Option<String>,
 running:bool,syncing:bool,successful_passes:u64,failed_passes:u64,sync_error:Option<String>,
 bookmark_received:usize,bookmark_sent:usize,
 received:usize,sent:usize,downloaded:usize,attached:usize,already_present:usize,downloaded_bytes:u64,
 asset_failures:Vec<Failure>,active_asset:Option<Asset>,
}
#[derive(Serialize)]
struct Failure{edition:String,error:String}
#[derive(Serialize)]
struct Asset{edition:String,received:u64,total:u64}
impl Network{
 pub(super) fn configured(&self)->bool{self.peer.is_some()}
 pub(super) fn configure(&mut self,h:homelibrary_core::RuntimeHandle,anchor:EnrollmentAnchor,device:DeviceId,seed:&[u8;32])->CommandResult<()>{
  if self.configured(){return Err("Disconnect current device credentials first".into());}
  let members=h.enrollment_members(anchor.clone()).map_err(err)?.wait().map_err(err)?;
  let peer=Arc::new(LanPeer::from_seed(h,anchor,device,seed).map_err(err)?);
  self.members=members.iter().map(|e|e.context.device.0.to_string()).collect();
  self.device=Some(device.0.to_string());self.peer=Some(peer);Ok(())
 }

 fn status(&self)->NetworkStatus{
  let l=self.listener.as_ref().map(LanListener::status).unwrap_or_default();
  let s=self.task.as_ref().map(LanSyncTask::status).unwrap_or_default();
  let e=s.last_report.unwrap_or_default();let a=s.last_asset_report.unwrap_or_default();let b=s.last_bookmark_report.unwrap_or_default();
  NetworkStatus{configured:self.peer.is_some(),device:self.device.clone(),members:self.members.clone(),
   listening:l.running,listen_address:self.listener.as_ref().map(|l|l.local_addr().to_string()),handled:l.handled,listener_failed:l.failed,listener_error:l.last_error,
   running:s.running,syncing:s.syncing,successful_passes:s.successful_passes,failed_passes:s.failed_passes,sync_error:s.last_error,
   bookmark_received:b.received.updated,bookmark_sent:b.sent.updated,
   received:e.received.inserted,sent:e.sent.inserted,downloaded:a.downloaded,attached:a.attached,already_present:a.already_present,downloaded_bytes:a.downloaded_bytes,
   asset_failures:a.failed.into_iter().map(|f|Failure{edition:f.edition.to_string(),error:f.error}).collect(),
   active_asset:s.active_asset.map(|v|Asset{edition:v.edition.to_string(),received:v.received,total:v.total})}
 }
 fn peer(&self)->CommandResult<Arc<LanPeer>>{self.peer.clone().ok_or_else(||"Load existing enrolled device credentials first".into())}
 pub(super) fn shutdown(&mut self)->CommandResult<()>{
  // Always stop both services before the owner, even if a worker failed.
  let task=self.task.take().map(LanSyncTask::shutdown).transpose();
  let listener=self.listener.take().map(LanListener::shutdown).transpose();
  self.peer=None;self.members.clear();self.device=None;
  task.map_err(err)?;listener.map_err(err)?;Ok(())
 }
}
fn uuid(s:&str)->CommandResult<Uuid>{let id=Uuid::parse_str(s).map_err(err)?;if id.is_nil(){return Err("nil identity".into());}Ok(id)}
#[cfg(not(target_os="android"))]
fn public_key(s:&str)->CommandResult<[u8;32]>{
 if s.len()!=64||!s.bytes().all(|b|b.is_ascii_hexdigit()){return Err("authority key must be 64 hex characters".into());}
 let mut k=[0;32];for (i,b) in k.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(err)?;}Ok(k)
}
#[cfg(not(target_os="android"))]
fn read_credential(path:&Path,max:usize,private:bool)->CommandResult<Vec<u8>>{
 let m=fs::symlink_metadata(path).map_err(err)?;
 if !m.is_file(){return Err("credential must be a regular file, not a symlink".into());}
 let file=File::open(path).map_err(err)?;let m=file.metadata().map_err(err)?;
 if !m.is_file()||m.len()==0||m.len()>max as u64{return Err("invalid credential file size".into());}
 if private&&m.permissions().mode()&0o077!=0{return Err("private credential must have owner-only permissions (chmod 600)".into());}
 let mut data=Vec::new();file.take(max as u64+1).read_to_end(&mut data).map_err(err)?;
 if data.len()>max||data.is_empty(){return Err("credential size changed".into());}Ok(data)
}
#[cfg(not(target_os="android"))]
fn choose(app:&AppHandle,label:&str,private:bool,max:usize)->CommandResult<Option<Vec<u8>>>{
 let picked=app.dialog().file().set_title(label).blocking_pick_file();
 picked.map(|p|{let path=p.into_path().map_err(err)?;read_credential(&path,max,private)}).transpose()
}
#[tauri::command]
pub(super) async fn network_status(app:AppHandle)->CommandResult<NetworkStatus>{
 blocking(move||{let state=app.state::<Desktop>();let n=state.network.lock().map_err(|_|"network state unavailable")?;Ok(n.status())}).await
}
#[tauri::command]
#[cfg(not(target_os="android"))]
pub(super) async fn network_load(app:AppHandle,trust:TrustInput)->CommandResult<NetworkStatus>{
 let h=handle(&app);blocking(move||{
  let anchor=EnrollmentAnchor::new(Scope{library:uuid(&trust.library)?,epoch:uuid(&trust.epoch)?},AuthorityId(uuid(&trust.authority)?),public_key(&trust.authority_key)?).map_err(err)?;
  let device=DeviceId(uuid(&trust.device)?);
  let state=app.state::<Desktop>();
  let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  if n.peer.is_some(){return Err("Disconnect current device credentials first".into());}
  // Check already committed roster before selecting a secret.
  let members=h.enrollment_members(anchor.clone()).map_err(err)?.wait().map_err(err)?;
  let Some(mut raw)=choose(&app,"Private Ed25519 seed (32 raw bytes)",true,32)? else{return Ok(n.status());};
  let mut seed=[0;32];
  if raw.len()!=32{raw.fill(0);return Err("device seed must contain exactly 32 raw bytes".into());}
  seed.copy_from_slice(&raw);raw.fill(0);
  let peer=LanPeer::from_seed(h,anchor,device,&seed);seed.fill(0);
  let peer=Arc::new(peer.map_err(err)?);
  n.members=members.iter().map(|e|e.context.device.0.to_string()).collect();
  n.device=Some(device.0.to_string());n.peer=Some(peer);Ok(n.status())
 }).await
}
#[tauri::command]
#[cfg(not(target_os="android"))]
pub(super) async fn network_listen(app:AppHandle,bind:String)->CommandResult<NetworkStatus>{
 blocking(move||{
  let address:SocketAddr=bind.parse().map_err(err)?;
  // Never silently bind on all interfaces. Explicit concrete local IP only.
  if address.ip().is_unspecified()||address.ip().is_multicast(){return Err("Choose a concrete local IP, not a wildcard".into());}
  let state=app.state::<Desktop>();let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  if n.listener.is_some(){return Err("Stop existing listener first".into());}
  let peer=n.peer()?;
  let Some(cert)=choose(&app,"TLS server leaf certificate (DER)",false,65536)? else{return Ok(n.status());};
  let Some(key)=choose(&app,"TLS server private key (PKCS#8 DER)",true,65536)? else{return Ok(n.status());};
  let tls=LanServerTls::from_der(cert,key).map_err(err)?;
  n.listener=Some(LanListener::start(peer,tls,address).map_err(err)?);Ok(n.status())
 }).await
}
#[tauri::command]
#[cfg(not(target_os="android"))]
pub(super) async fn network_sync(app:AppHandle,endpoint:EndpointInput)->CommandResult<NetworkStatus>{
 blocking(move||{
  if !(5..=86400).contains(&endpoint.interval_seconds){return Err("interval must be 5–86400 seconds".into());}
  let address:SocketAddr=endpoint.address.parse().map_err(err)?;
  if address.ip().is_unspecified()||address.ip().is_multicast()||address.port()==0{return Err("invalid endpoint address".into());}
  let device=DeviceId(uuid(&endpoint.device)?);
  let ep=LanEndpoint::explicit(address,endpoint.name,device).map_err(err)?;
  let state=app.state::<Desktop>();let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  if n.task.is_some(){return Err("Stop existing sync task first".into());}
  let peer=n.peer()?;
  if n.device.as_deref()==Some(&endpoint.device)||!n.members.contains(&device.0.to_string()){return Err("target is not another enrolled device".into());}
  let Some(ca)=choose(&app,"Independently trusted peer CA (DER)",false,65536)? else{return Ok(n.status());};
  let tls=LanClientTls::from_der(ca).map_err(err)?;
  let interval=Duration::from_secs(endpoint.interval_seconds);
  n.task=Some(if endpoint.auto_attach&&endpoint.download_assets{LanSyncTask::start_with_attachment(peer,tls,ep,interval,endpoint.download_bookmarks)}else if endpoint.download_bookmarks{LanSyncTask::start_with_bookmarks(peer,tls,ep,interval,endpoint.download_assets)}else if endpoint.download_assets{LanSyncTask::start_with_assets(peer,tls,ep,interval)}else{LanSyncTask::start(peer,tls,ep,interval)}.map_err(err)?);
  Ok(n.status())
 }).await
}
#[tauri::command]
pub(super) async fn network_stop(app:AppHandle,service:String)->CommandResult<NetworkStatus>{
 blocking(move||{
  let state=app.state::<Desktop>();let _pairing=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  match service.as_str(){
   "sync"=>{if let Some(task)=n.task.take(){task.shutdown().map_err(err)?;}},
   "listener"=>{if let Some(l)=n.listener.take(){l.shutdown().map_err(err)?;}},
   "all"=>{state.progress.disable();n.shutdown()?;},
   _=>return Err("unknown network service".into()),
  }Ok(n.status())
 }).await
}
#[cfg(all(test,not(target_os="android")))]
mod tests{
 use super::*;
 #[test]fn validates_credential_permissions_and_bounds(){
  let d=tempfile::tempdir().unwrap();let p=d.path().join("seed");fs::write(&p,[3;32]).unwrap();
  fs::set_permissions(&p,fs::Permissions::from_mode(0o644)).unwrap();
  assert!(read_credential(&p,32,true).is_err());
  fs::set_permissions(&p,fs::Permissions::from_mode(0o600)).unwrap();
  assert_eq!(read_credential(&p,32,true).unwrap(),vec![3;32]);
  assert!(read_credential(&p,31,true).is_err());
  let link=d.path().join("link");std::os::unix::fs::symlink(&p,&link).unwrap();
  assert!(read_credential(&link,32,true).is_err());
  assert!(public_key(&"g".repeat(64)).is_err());
  assert_eq!(public_key(&"01".repeat(32)).unwrap(),[1;32]);
  assert!(!Network::default().status().configured);
 }
}


#[tauri::command]
#[cfg(not(target_os="android"))]
pub(super) async fn network_tls_offer(app:AppHandle)->CommandResult<String>{
 use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};
 blocking(move||{
  let state=app.state::<Desktop>();let n=state.network.lock().map_err(|_|"network state unavailable")?;
  let peer=n.peer()?;
  let creds=crate::tls_provision::load_or_create(&crate::backup_file::credential_root(&app)?,&peer)?;
  Ok(URL_SAFE_NO_PAD.encode(creds.offer))
 }).await
}
#[tauri::command]
#[cfg(not(target_os="android"))]
pub(super) async fn network_listen_auto(app:AppHandle,bind:String)->CommandResult<NetworkStatus>{
 blocking(move||{
  let address:SocketAddr=bind.parse().map_err(err)?;
  if address.ip().is_unspecified()||address.ip().is_multicast(){return Err("Choose a concrete local IP, not a wildcard".into());}
  let state=app.state::<Desktop>();let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  if n.listener.is_some(){return Err("Stop existing listener first".into());}
  let peer=n.peer()?;
  let creds=crate::tls_provision::load_or_create(&crate::backup_file::credential_root(&app)?,&peer)?;
  n.listener=Some(LanListener::start(peer,creds.server,address).map_err(err)?);Ok(n.status())
 }).await
}
#[derive(Deserialize)]
pub(super) struct AutoEndpoint{address:String,device:String,interval_seconds:u64,download_assets:bool,offer:String,#[serde(default)] download_bookmarks:bool,#[serde(default)] auto_attach:bool}
#[tauri::command]
pub(super) async fn network_sync_auto(app:AppHandle,endpoint:AutoEndpoint)->CommandResult<NetworkStatus>{
 use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};
 blocking(move||{
  if !(5..=86400).contains(&endpoint.interval_seconds){return Err("interval must be 5–86400 seconds".into());}
  let address:SocketAddr=endpoint.address.parse().map_err(err)?;
  if address.ip().is_unspecified()||address.ip().is_multicast()||address.port()==0{return Err("invalid endpoint address".into());}
  if endpoint.offer.len()>2*homelibrary_core::lan::MAX_TLS_OFFER_BYTES{return Err("TLS offer size limit".into());}
  let offer=URL_SAFE_NO_PAD.decode(endpoint.offer.trim()).map_err(err)?;
  let device=DeviceId(uuid(&endpoint.device)?);
  let state=app.state::<Desktop>();let mut n=state.network.lock().map_err(|_|"network state unavailable")?;
  if n.task.is_some(){return Err("Stop existing sync task first".into());}
  let peer=n.peer()?;
  let (tls,ep)=peer.provisioned_endpoint(address,device,&offer).map_err(err)?;
  let interval=Duration::from_secs(endpoint.interval_seconds);
  n.task=Some(if endpoint.auto_attach&&endpoint.download_assets{LanSyncTask::start_with_attachment(peer,tls,ep,interval,endpoint.download_bookmarks)}else if endpoint.download_bookmarks{LanSyncTask::start_with_bookmarks(peer,tls,ep,interval,endpoint.download_assets)}else if endpoint.download_assets{LanSyncTask::start_with_assets(peer,tls,ep,interval)}else{LanSyncTask::start(peer,tls,ep,interval)}.map_err(err)?);
  Ok(n.status())
 }).await
}
