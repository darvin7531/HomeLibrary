use super::{LanPeer,LanClientTls,LanEndpoint,invalid,write_frame,read_frame,ASSET_INFO,ASSET_MANIFEST,ASSET_RANGE,ASSET_DATA};
use crate::{Result,media::{AssetManifest,AssetProgress,MANIFEST_BYTES,MEDIA_CHUNK}};
use uuid::Uuid;
impl LanPeer{
 pub fn fetch_asset_manifest(&self,tls:&LanClientTls,endpoint:&LanEndpoint,edition:Uuid)->Result<AssetManifest>{
  let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
  let mut req=vec![ASSET_INFO];req.extend_from_slice(edition.as_bytes());write_frame(&mut stream,&req)?;
  let reply=read_frame(&mut stream,MANIFEST_BYTES+1)?;
  if reply.len()!=MANIFEST_BYTES+1||reply[0]!=ASSET_MANIFEST{return Err(invalid("asset manifest reply"));}
  let m=AssetManifest::decode(&reply[1..])?;
  if m.edition!=edition{return Err(invalid("asset edition mismatch"));}
  Ok(m)
 }
 pub fn fetch_asset_range(&self,tls:&LanClientTls,endpoint:&LanEndpoint,m:&AssetManifest,offset:u64,len:usize)->Result<Vec<u8>>{
  crate::media::range(offset,len,m.size)?;
  let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
  let mut req=vec![ASSET_RANGE];req.extend_from_slice(m.edition.as_bytes());req.extend_from_slice(&m.hash);
  req.extend_from_slice(&offset.to_be_bytes());req.extend_from_slice(&(len as u32).to_be_bytes());write_frame(&mut stream,&req)?;
  let reply=read_frame(&mut stream,len+9)?;
  if reply.len()!=len+9||reply[0]!=ASSET_DATA||reply[1..9]!=offset.to_be_bytes(){return Err(invalid("asset range reply"));}
  Ok(reply[9..].to_vec())
 }
 /// Resume from persisted offset. Only complete verified files are published.
 pub fn download_asset(&self,tls:&LanClientTls,endpoint:&LanEndpoint,edition:Uuid)->Result<AssetProgress>{
  let m=self.fetch_asset_manifest(tls,endpoint,edition)?;
  let progress=self.runtime.remember_asset(self.anchor.clone(),m)?.wait()?;
  if progress.complete{return Ok(progress);}
  let mut offset=progress.received;
  while offset<m.size{
   let len=(m.size-offset).min(MEDIA_CHUNK as u64) as usize;
   let data=self.fetch_asset_range(tls,endpoint,&m,offset,len)?;
   offset=self.runtime.append_asset_range(self.anchor.clone(),edition,offset,data)?.wait()?;
  }
  self.runtime.finish_asset(self.anchor.clone(),edition)?.wait()
 }
}
