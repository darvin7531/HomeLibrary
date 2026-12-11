//! Immutable signed file declaration independent of reading history.
use crate::{Error,Result,history::{Scope,OpId,MAX_INTEGER},replication::{AuthorityId,DeviceId}};
use uuid::Uuid;
pub const MAX_MEDIA_BYTES:u64=8*1024*1024*1024;
pub const MEDIA_CHUNK:usize=256*1024;
pub const MANIFEST_BYTES:usize=209;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
#[repr(u8)]
pub enum MediaFormat{Txt=1,Epub=2,Fb2=3,Pdf=4,Mp3=5,M4b=6,Ogg=7,Flac=8,Wav=9,M4a=10}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct AssetManifest{
 pub scope:Scope,pub authority:AuthorityId,pub author:DeviceId,pub creation:OpId,pub edition:Uuid,
 pub size:u64,pub hash:[u8;32],pub format:MediaFormat,pub signature:[u8;64],
}
fn bad()->Error{Error::Invalid("invalid asset manifest".into())}
impl AssetManifest{
 fn body(&self)->Vec<u8>{
  let mut b=Vec::new();
  for id in [self.scope.library,self.scope.epoch,self.authority.0,self.author.0,self.creation.origin,self.edition]{b.extend_from_slice(id.as_bytes());}
  b.extend_from_slice(&self.creation.seq.to_be_bytes());b.extend_from_slice(&self.size.to_be_bytes());b.extend_from_slice(&self.hash);b.push(self.format as u8);b
 }
 pub fn message(&self)->Result<Vec<u8>>{
  if [self.scope.library,self.scope.epoch,self.authority.0,self.author.0,self.creation.origin,self.edition].iter().any(Uuid::is_nil)
    || !(1..=MAX_INTEGER).contains(&self.creation.seq)||!(1..=MAX_MEDIA_BYTES).contains(&self.size)
    ||(self.format==MediaFormat::Txt&&self.size>crate::transfer::MAX_SHARED_TXT_BYTES){return Err(bad());}
  let mut b=b"HomeLibrary/asset-manifest/v1\0".to_vec();b.extend(self.body());Ok(b)
 }
 pub fn encode(&self)->Result<Vec<u8>>{self.message()?;let mut b=self.body();b.extend_from_slice(&self.signature);Ok(b)}
 pub fn decode(b:&[u8])->Result<Self>{
  if b.len()!=MANIFEST_BYTES{return Err(bad());}
  let id=|i:usize|Uuid::from_slice(&b[i..i+16]).map_err(|_|bad());
  let num=|i:usize|u64::from_be_bytes(b[i..i+8].try_into().expect("fixed length"));
  let format=match b[144]{1=>MediaFormat::Txt,2=>MediaFormat::Epub,3=>MediaFormat::Fb2,4=>MediaFormat::Pdf,
    5=>MediaFormat::Mp3,6=>MediaFormat::M4b,7=>MediaFormat::Ogg,8=>MediaFormat::Flac,9=>MediaFormat::Wav,10=>MediaFormat::M4a,_=>return Err(bad())};
  let m=Self{scope:Scope{library:id(0)?,epoch:id(16)?},authority:AuthorityId(id(32)?),author:DeviceId(id(48)?),
    creation:OpId{origin:id(64)?,seq:num(96)},edition:id(80)?,size:num(104),hash:b[112..144].try_into().expect("fixed length"),
    format,signature:b[145..209].try_into().expect("fixed length")};
  m.message()?;Ok(m)
 }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct AssetProgress{pub received:u64,pub total:u64,pub complete:bool}
pub(crate) fn range(offset:u64,len:usize,total:u64)->Result<()>{
 if len==0||len>MEDIA_CHUNK||total>MAX_MEDIA_BYTES||offset.checked_add(len as u64).is_none_or(|end|end>total){return Err(bad());}Ok(())
}

/// Bounded advertised manifest inventory. Availability is a hint, not proof.
pub const ASSET_PAGE_LIMIT:usize=32;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AssetPage {pub manifests:Vec<AssetManifest>}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct SharedMediaEntry{pub edition:Uuid,pub title:String,pub author:String,pub format:Option<MediaFormat>,pub bytes:Option<u64>,pub available:bool,pub local:bool,pub metadata_conflict:bool}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct SharedMediaPage{pub items:Vec<SharedMediaEntry>,pub next:Option<Uuid>}
