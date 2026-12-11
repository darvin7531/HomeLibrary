//! Portable native certificate provisioning. No private material enters the WebView.
use crate::{CommandResult,err};
use homelibrary_core::lan::{LanPeer,LanServerTls,device_tls_name,MAX_TLS_OFFER_BYTES};
use std::{fs::{self,File},io::{Read,Write},os::unix::fs::PermissionsExt,path::{Path,PathBuf}};
const MAX_CERT:usize=16*1024;
const MAX_KEY:usize=16*1024;
const MAGIC:&[u8;8]=b"HLTLS001";
pub(crate) struct Credentials{pub offer:Vec<u8>,pub server:LanServerTls}
fn read_bounded(path:&Path,max:usize,private:bool)->CommandResult<Vec<u8>>{
 let m=fs::symlink_metadata(path).map_err(err)?;
 if !m.is_file()||m.len()==0||m.len()>max as u64||private&&m.permissions().mode()&0o077!=0{return Err("invalid TLS credential file".into());}
 let f=File::open(path).map_err(err)?;let mut data=Vec::new();
 f.take(max as u64+1).read_to_end(&mut data).map_err(err)?;
 if data.is_empty()||data.len()>max{return Err("TLS credential size limit".into());}Ok(data)
}
fn generate(peer:&LanPeer)->CommandResult<(Vec<u8>,Vec<u8>,Vec<u8>)>{
 use rcgen::{BasicConstraints,CertificateParams,DnType,ExtendedKeyUsagePurpose,IsCa,Issuer,KeyPair,KeyUsagePurpose,PKCS_ECDSA_P256_SHA256};
 use time::{Duration,OffsetDateTime};
 let name=device_tls_name(peer.device_id());
 let now=OffsetDateTime::now_utc();
 let start=now.checked_sub(Duration::days(1)).ok_or("Invalid certificate clock")?;
 let ca_end=now.checked_add(Duration::days(3650)).ok_or("Invalid certificate clock")?;
 let leaf_end=now.checked_add(Duration::days(365)).ok_or("Invalid certificate clock")?;
 let mut ca_params=CertificateParams::new(Vec::<String>::new()).map_err(err)?;
 ca_params.distinguished_name.push(DnType::CommonName,"HomeLibrary device CA");
 ca_params.is_ca=IsCa::Ca(BasicConstraints::Constrained(0));
 ca_params.key_usages=vec![KeyUsagePurpose::KeyCertSign,KeyUsagePurpose::CrlSign];
 ca_params.not_before=start;ca_params.not_after=ca_end;
 let ca_key=KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
 let ca=ca_params.self_signed(&ca_key).map_err(err)?;
 let issuer=Issuer::new(ca_params,ca_key);
 let mut leaf_params=CertificateParams::new(vec![name.clone()]).map_err(err)?;
 leaf_params.distinguished_name.push(DnType::CommonName,name);
 leaf_params.is_ca=IsCa::ExplicitNoCa;
 leaf_params.key_usages=vec![KeyUsagePurpose::DigitalSignature];
 leaf_params.extended_key_usages=vec![ExtendedKeyUsagePurpose::ServerAuth];
 leaf_params.use_authority_key_identifier_extension=true;
 leaf_params.not_before=start;leaf_params.not_after=leaf_end;
 let leaf_key=KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
 let leaf=leaf_params.signed_by(&leaf_key,&issuer).map_err(err)?;
 // Only leaf private key is persisted. CA signing key is not retained.
 let offer=peer.signed_tls_root(ca.der().as_ref()).map_err(err)?;
 Ok((offer,leaf.der().as_ref().to_vec(),leaf_key.serialize_der()))
}
fn unpack(raw:&[u8])->CommandResult<(Vec<u8>,Vec<u8>,Vec<u8>)>{
 if raw.get(..8)!=Some(MAGIC.as_slice()){return Err("invalid TLS bundle version".into());}
 let mut pos=8;let mut fields=Vec::new();
 for max in [MAX_TLS_OFFER_BYTES,MAX_CERT,MAX_KEY]{
  let n=u32::from_be_bytes(raw.get(pos..pos+4).ok_or("truncated TLS bundle")?.try_into().map_err(err)?) as usize;pos+=4;
  if n==0||n>max{return Err("invalid TLS bundle field size".into());}
  let bytes=raw.get(pos..pos+n).ok_or("truncated TLS bundle")?.to_vec();pos+=n;fields.push(bytes);
 }
 if pos!=raw.len(){return Err("trailing TLS bundle bytes".into());}
 let key=fields.pop().ok_or("missing TLS key")?;let cert=fields.pop().ok_or("missing TLS certificate")?;
 let offer=fields.pop().ok_or("missing TLS offer")?;Ok((offer,cert,key))
}
fn bundle_path(parent:&Path,peer:&LanPeer)->PathBuf{parent.join(format!("tls-{}.private",peer.device_id().0))}
pub(crate) fn load_or_create(parent:&Path,peer:&LanPeer)->CommandResult<Credentials>{
 fs::create_dir_all(parent).map_err(err)?;
 let path=bundle_path(parent,peer);
 let (offer,cert,key)=match fs::symlink_metadata(&path){
  Ok(_)=>unpack(&read_bounded(&path,20+MAX_TLS_OFFER_BYTES+MAX_CERT+MAX_KEY,true)?)?,
  Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
   let (offer,cert,key)=generate(peer)?;
   // Validate before publishing a private bundle. Never silently replace.
   LanServerTls::from_der(cert.clone(),key.clone()).map_err(err)?;
   let mut t=tempfile::NamedTempFile::new_in(parent).map_err(err)?;
   t.as_file().set_permissions(fs::Permissions::from_mode(0o600)).map_err(err)?;
   t.write_all(MAGIC).map_err(err)?;
   for field in [&offer,&cert,&key]{t.write_all(&(field.len() as u32).to_be_bytes()).map_err(err)?;t.write_all(field).map_err(err)?;}
   t.as_file().sync_all().map_err(err)?;t.persist_noclobber(&path).map_err(err)?;
   File::open(parent).map_err(err)?.sync_all().map_err(err)?;(offer,cert,key)
  }
  Err(e)=>return Err(err(e)),
 };
 peer.tls_root_from_offer(peer.device_id(),&offer).map_err(err)?;
 let server=LanServerTls::from_der(cert,key).map_err(err)?;
 Ok(Credentials{offer,server})
}

#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::{Runtime,RuntimeConfig,pairing::{self,Offer,Request},lan::LanListener};
 use uuid::Uuid;
 use std::sync::Arc;
 #[test]fn generated_certificate_authenticates_enrolled_peer_and_survives_reload(){
  let a=tempfile::tempdir().unwrap();let b=tempfile::tempdir().unwrap();let tls=tempfile::tempdir().unwrap();
  let host=Runtime::start(a.path(),RuntimeConfig::default()).unwrap();let guest=Runtime::start(b.path(),RuntimeConfig::default()).unwrap();
  let h=host.handle();let g=guest.handle();let i=h.identity().unwrap().wait().unwrap();let j=g.identity().unwrap().wait().unwrap();
  let scope=h.init_history().unwrap().wait().unwrap();let authority=[1;32];let owner_seed=[2;32];let guest_seed=[3;32];
  let offer=Offer::new(scope,Uuid::parse_str(&i.profile_id).unwrap(),&authority).unwrap();let anchor=offer.anchor().unwrap();
  h.initialize_enrollment(anchor.clone()).unwrap().wait().unwrap();
  let own=Request::new(offer,Uuid::parse_str(&i.origin_id).unwrap(),&owner_seed).unwrap();let own_e=pairing::commit_request(&h,&own,&authority).unwrap();
  let req=Request::new(offer,Uuid::parse_str(&j.origin_id).unwrap(),&guest_seed).unwrap();let candidate=pairing::commit_request(&h,&req,&authority).unwrap();
  let grant=pairing::grant(offer,&own_e,&candidate,&authority).unwrap();
  g.join_shared_library(anchor.clone(),pairing::read_grant(&grant,&req).unwrap()).unwrap().wait().unwrap();
  let server=Arc::new(LanPeer::from_seed(h.clone(),anchor.clone(),own.context.device,&owner_seed).unwrap());
  let client=Arc::new(LanPeer::from_seed(g.clone(),anchor.clone(),req.context.device,&guest_seed).unwrap());
  let creds=load_or_create(tls.path(),&server).unwrap();
  let reopened=load_or_create(tls.path(),&server).unwrap();assert_eq!(creds.offer,reopened.offer);
  assert_eq!(fs::metadata(bundle_path(tls.path(),&server)).unwrap().permissions().mode()&0o777,0o600);
  let listener=LanListener::start(server.clone(),reopened.server,"127.0.0.1:0".parse().unwrap()).unwrap();
  let mut altered=creds.offer.clone();let last=altered.len()-1;altered[last]^=1;
  assert!(client.provisioned_endpoint(listener.local_addr(),own.context.device,&altered).is_err());
  assert!(client.tls_root_from_offer(req.context.device,&creds.offer).is_err());
  let (trust,endpoint)=client.provisioned_endpoint(listener.local_addr(),own.context.device,&creds.offer).unwrap();
  client.sync_from(&trust,&endpoint).unwrap();
  // Each enrolled device can now be an independently authenticated
  // listener. Publish different books and pull both ways.
  let source=tempfile::tempdir().unwrap();
  let one=source.path().join("Host.mp3");fs::write(&one,b"host audio bytes").unwrap();
  let two=source.path().join("Guest.mp3");fs::write(&two,b"guest audio bytes").unwrap();
  let m=h.import_local_media(one).unwrap().wait().unwrap();
  let n=g.import_local_media(two).unwrap().wait().unwrap();
  let ma=h.publish_local_media(anchor.clone(),own.context.device,owner_seed,m.id).unwrap().wait().unwrap();
  let na=g.publish_local_media(anchor.clone(),req.context.device,guest_seed,n.id).unwrap().wait().unwrap();
  client.sync_both(&trust,&endpoint).unwrap();
  client.download_asset(&trust,&endpoint,ma.edition).unwrap();
  let attached=g.attach_shared_media(anchor.clone(),ma.edition).unwrap().wait().unwrap();
  let (_,file)=g.local_audio_source(attached.id).unwrap().wait().unwrap();
  assert_eq!(fs::read(file).unwrap(),b"host audio bytes");
  let reverse=load_or_create(tls.path(),&client).unwrap();
  assert_ne!(reverse.offer,creds.offer);
  let reverse_listener=LanListener::start(client.clone(),reverse.server,"127.0.0.1:0".parse().unwrap()).unwrap();
  assert!(server.provisioned_endpoint(reverse_listener.local_addr(),req.context.device,&creds.offer).is_err());
  let (reverse_trust,reverse_endpoint)=server.provisioned_endpoint(reverse_listener.local_addr(),req.context.device,&reverse.offer).unwrap();
  server.sync_both(&reverse_trust,&reverse_endpoint).unwrap();
  server.download_asset(&reverse_trust,&reverse_endpoint,na.edition).unwrap();
  let attached=h.attach_shared_media(anchor,na.edition).unwrap().wait().unwrap();
  let (_,file)=h.local_audio_source(attached.id).unwrap().wait().unwrap();
  assert_eq!(fs::read(file).unwrap(),b"guest audio bytes");
  reverse_listener.shutdown().unwrap();
  listener.shutdown().unwrap();drop(server);drop(client);host.shutdown().unwrap();guest.shutdown().unwrap();
 }
}
