use super::{LanPeer,LanClientTls,LanEndpoint,invalid,write_frame,read_frame,ASSET_INFO,ASSET_MANIFEST,ASSET_RANGE,ASSET_DATA,ASSET_LIST,ASSET_PAGE};
use crate::{Result,media::{AssetManifest,AssetProgress,MANIFEST_BYTES,MEDIA_CHUNK,ASSET_PAGE_LIMIT,AssetPage}};
use uuid::Uuid;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ActiveAsset {pub edition:Uuid,pub received:u64,pub total:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AssetFailure {pub edition:Uuid,pub error:String}
#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct AssetSyncReport {pub downloaded:usize,pub attached:usize,pub already_present:usize,pub failed:Vec<AssetFailure>,pub downloaded_bytes:u64}

impl LanPeer{
 pub fn fetch_asset_page(&self,tls:&LanClientTls,endpoint:&LanEndpoint,after:Uuid,limit:usize)->Result<AssetPage>{
  if !(1..=ASSET_PAGE_LIMIT).contains(&limit){return Err(invalid("asset page limit"));}
  let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
  let mut req=vec![ASSET_LIST];req.extend_from_slice(after.as_bytes());req.extend_from_slice(&(limit as u16).to_be_bytes());
  write_frame(&mut stream,&req)?;
  let reply=read_frame(&mut stream,3+limit*MANIFEST_BYTES)?;
  if reply.len()<3||reply[0]!=ASSET_PAGE{return Err(invalid("asset page reply"));}
  let count=u16::from_be_bytes([reply[1],reply[2]]) as usize;
  if count>limit||reply.len()!=3+count*MANIFEST_BYTES{return Err(invalid("asset page count"));}
  let mut manifests=Vec::with_capacity(count);let mut cursor=after;
  for chunk in reply[3..].chunks_exact(MANIFEST_BYTES){
   let m=AssetManifest::decode(chunk)?;
   if m.edition<=cursor{return Err(invalid("asset page order"));}
   cursor=m.edition;manifests.push(m);
  }
  Ok(AssetPage{manifests})
 }
 /// Pull missing files from one explicitly trusted endpoint. A failed
 /// individual asset does not block unrelated assets in this pass.
 pub fn sync_assets(&self,tls:&LanClientTls,endpoint:&LanEndpoint)->Result<AssetSyncReport>{
  self.sync_assets_until(tls,endpoint,&||false,&mut |_|{},false)
 }
 pub(super) fn sync_assets_until(&self,tls:&LanClientTls,endpoint:&LanEndpoint,stop:&impl Fn()->bool,
  active:&mut impl FnMut(Option<ActiveAsset>),attach:bool)->Result<AssetSyncReport>{
  let mut report=AssetSyncReport::default();let mut cursor=Uuid::nil();let mut seen=0;
  loop{
   if stop(){return Err(invalid("asset synchronization cancelled"));}
   let page=self.fetch_asset_page(tls,endpoint,cursor,ASSET_PAGE_LIMIT)?;
   if page.manifests.is_empty(){break;}
   for m in page.manifests{
    if stop(){return Err(invalid("asset synchronization cancelled"));}
    seen+=1;if seen>crate::catalog::MAX_CATALOG_FACTS{return Err(invalid("asset inventory capacity"));}
    cursor=m.edition;
    let result=(||->Result<(bool,u64)>{
     let progress=self.runtime.remember_asset(self.anchor.clone(),m)?.wait()?;
     if progress.complete{return Ok((true,0));}
     let initial=progress.received;let mut offset=initial;
     active(Some(ActiveAsset{edition:m.edition,received:offset,total:m.size}));
     while offset<m.size{
      if stop(){return Err(invalid("asset synchronization cancelled"));}
      let len=(m.size-offset).min(MEDIA_CHUNK as u64) as usize;
      let data=self.fetch_asset_range(tls,endpoint,&m,offset,len)?;
      offset=self.runtime.append_asset_range(self.anchor.clone(),m.edition,offset,data)?.wait()?;
      active(Some(ActiveAsset{edition:m.edition,received:offset,total:m.size}));
     }
     let done=self.runtime.finish_asset(self.anchor.clone(),m.edition)?.wait()?;
     if !done.complete{return Err(invalid("asset not complete"));}
     Ok((false,m.size-initial))
    })();
    active(None);
    if stop(){return Err(invalid("asset synchronization cancelled"));}
    match result{
     Ok((present,bytes))=>{
      if present{report.already_present+=1;}else{report.downloaded+=1;report.downloaded_bytes+=bytes;}
      if attach{
       match self.runtime.auto_attach_asset(self.anchor.clone(),m.edition).and_then(|ticket|ticket.wait()){
        Ok(true)=>report.attached+=1,Ok(false)=>{},
        Err(e)=>report.failed.push(AssetFailure{edition:m.edition,error:format!("attach: {e}")}),
       }
      }
     },
     Err(e)=>report.failed.push(AssetFailure{edition:m.edition,error:e.to_string()}),
    }
   }
  }
  Ok(report)
 }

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
