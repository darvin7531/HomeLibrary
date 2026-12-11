//! Linux native certificate provisioning. No private material enters the WebView.
use crate::{CommandResult,err};
use homelibrary_core::lan::{LanPeer,LanServerTls,device_tls_name,MAX_TLS_OFFER_BYTES};
use std::{fs::{self,File},io::{Read,Write},os::unix::fs::PermissionsExt,path::{Path,PathBuf},process::{Command,Stdio},time::{Duration,Instant},thread};
const MAX_CERT:usize=16*1024;
const MAX_KEY:usize=16*1024;
const MAGIC:&[u8;8]=b"HLTLS001";
pub(crate) struct Credentials{pub offer:Vec<u8>,pub server:LanServerTls}
fn openssl(dir:&Path,args:&[&str])->CommandResult<()>{
 let mut child=Command::new("/usr/bin/openssl").args(args).current_dir(dir)
  .env_clear().env("LC_ALL","C").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
  .spawn().map_err(|e|format!("OpenSSL unavailable: {e}"))?;
 let start=Instant::now();
 loop{
  match child.try_wait(){
   Ok(Some(s))=>return if s.success(){Ok(())}else{Err(format!("OpenSSL certificate operation failed ({})",args[0]))},
   Ok(None) if start.elapsed()<Duration::from_secs(30)=>thread::sleep(Duration::from_millis(20)),
   _=>{let _=child.kill();let _=child.wait();return Err("OpenSSL operation timed out or failed".into());}
  }
 }
}
fn read_bounded(path:&Path,max:usize,private:bool)->CommandResult<Vec<u8>>{
 let m=fs::symlink_metadata(path).map_err(err)?;
 if !m.is_file()||m.len()==0||m.len()>max as u64||private&&m.permissions().mode()&0o077!=0{return Err("invalid TLS credential file".into());}
 let f=File::open(path).map_err(err)?;let mut data=Vec::new();
 f.take(max as u64+1).read_to_end(&mut data).map_err(err)?;
 if data.is_empty()||data.len()>max{return Err("TLS credential size limit".into());}Ok(data)
}
fn generate(parent:&Path,peer:&LanPeer)->CommandResult<(Vec<u8>,Vec<u8>,Vec<u8>)>{
 let temp=tempfile::tempdir_in(parent).map_err(err)?;let dir=temp.path();
 fs::set_permissions(dir,fs::Permissions::from_mode(0o700)).map_err(err)?;
 let name=device_tls_name(peer.device_id());
 // Config and arguments are fixed except for a canonical UUID-derived DNS name.
 fs::write(dir.join("ca.cnf"),"[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ca\n[dn]\nCN=HomeLibrary device CA\n[ca]\nbasicConstraints=critical,CA:TRUE,pathlen:0\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n").map_err(err)?;
 fs::write(dir.join("leaf.cnf"),format!("[req]\nprompt=no\ndistinguished_name=dn\n[dn]\nCN={name}\n[leaf]\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:{name}\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n")).map_err(err)?;
 openssl(dir,&["req","-new","-x509","-newkey","ec","-pkeyopt","ec_paramgen_curve:prime256v1","-nodes","-days","3650","-sha256","-config","ca.cnf","-keyout","ca.key","-out","ca.pem"])?;
 openssl(dir,&["req","-new","-newkey","ec","-pkeyopt","ec_paramgen_curve:prime256v1","-nodes","-config","leaf.cnf","-keyout","leaf.key","-out","leaf.csr"])?;
 openssl(dir,&["x509","-req","-in","leaf.csr","-CA","ca.pem","-CAkey","ca.key","-set_serial","1","-days","365","-sha256","-extfile","leaf.cnf","-extensions","leaf","-out","leaf.pem"])?;
 openssl(dir,&["verify","-CAfile","ca.pem","-purpose","sslserver","-verify_hostname",&name,"leaf.pem"])?;
 openssl(dir,&["x509","-in","ca.pem","-outform","DER","-out","ca.der"])?;
 openssl(dir,&["x509","-in","leaf.pem","-outform","DER","-out","leaf.der"])?;
 openssl(dir,&["pkcs8","-topk8","-nocrypt","-in","leaf.key","-outform","DER","-out","leaf.der.key"])?;
 let ca=read_bounded(&dir.join("ca.der"),MAX_CERT,false)?;
 let cert=read_bounded(&dir.join("leaf.der"),MAX_CERT,false)?;
 let key=read_bounded(&dir.join("leaf.der.key"),MAX_KEY,true)?;
 // CA secret is not persisted; the private temporary directory is removed.
 Ok((peer.signed_tls_root(&ca).map_err(err)?,cert,key))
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
   let (offer,cert,key)=generate(parent,peer)?;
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
  let server=Arc::new(LanPeer::from_seed(h,anchor.clone(),own.context.device,&owner_seed).unwrap());
  let client=LanPeer::from_seed(g,anchor,req.context.device,&guest_seed).unwrap();
  let creds=load_or_create(tls.path(),&server).unwrap();
  let reopened=load_or_create(tls.path(),&server).unwrap();assert_eq!(creds.offer,reopened.offer);
  assert_eq!(fs::metadata(bundle_path(tls.path(),&server)).unwrap().permissions().mode()&0o777,0o600);
  let listener=LanListener::start(server.clone(),reopened.server,"127.0.0.1:0".parse().unwrap()).unwrap();
  let mut altered=creds.offer.clone();let last=altered.len()-1;altered[last]^=1;
  assert!(client.provisioned_endpoint(listener.local_addr(),own.context.device,&altered).is_err());
  assert!(client.tls_root_from_offer(req.context.device,&creds.offer).is_err());
  let (trust,endpoint)=client.provisioned_endpoint(listener.local_addr(),own.context.device,&creds.offer).unwrap();
  client.sync_from(&trust,&endpoint).unwrap();
  listener.shutdown().unwrap();drop(server);drop(client);host.shutdown().unwrap();guest.shutdown().unwrap();
 }
}
