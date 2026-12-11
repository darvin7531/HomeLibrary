//! Separate signed per-device progress snapshots for non-TXT formats.
//! Not reading history, coverage, or an automatic resume decision.
use crate::{Error,Result,history::{Scope,OpId,MAX_INTEGER},replication::{AuthorityId,DeviceId},media::MediaFormat,
 local_media::{MAX_EBOOK_TEXT,MAX_PDF_PAGES}};
use uuid::Uuid;
pub const BOOKMARK_BYTES:usize=273;
pub const BOOKMARK_PAGE_LIMIT:usize=32;
pub const MAX_BOOKMARK_HEADS:usize=crate::catalog::MAX_CATALOG_FACTS*crate::replication::MAX_EPOCH_MEMBERS;
pub const MAX_AUDIO_MS:u64=u64::MAX/1_000_000;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum MediaCoordinate{
 Ebook{fingerprint:[u8;32],text_len:u64,byte_offset:u64},
 Pdf{page:u32,pages:u32},
 Audio{position_ms:u64},
}
impl MediaCoordinate{
 pub fn validate(self,format:MediaFormat)->Result<()>{
  let ok=match self{
   Self::Ebook{fingerprint,text_len,byte_offset}=>format.is_ebook()&&fingerprint!=[0;32]&&(1..=MAX_EBOOK_TEXT).contains(&text_len)&&byte_offset<=text_len,
   Self::Pdf{page,pages}=>format==MediaFormat::Pdf&&(1..=MAX_PDF_PAGES).contains(&pages)&&(1..=pages).contains(&page),
   Self::Audio{position_ms}=>format.is_audio()&&position_ms<=MAX_AUDIO_MS,
  };
  if !ok{return Err(bad("format or coordinate bounds"));}Ok(())
 }
 pub fn same_space(self,other:Self)->bool{match(self,other){
  (Self::Ebook{fingerprint:a,text_len:x,..},Self::Ebook{fingerprint:b,text_len:y,..})=>a==b&&x==y,
  (Self::Pdf{pages:a,..},Self::Pdf{pages:b,..})=>a==b,
  (Self::Audio{..},Self::Audio{..})=>true,_=>false,
 }}
 pub fn position(self)->u64{match self{Self::Ebook{byte_offset,..}=>byte_offset,Self::Pdf{page,..}=>page as u64,Self::Audio{position_ms}=>position_ms}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct MediaPosition{pub coordinate:MediaCoordinate,pub revision:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct MediaBookmark{
 pub scope:Scope,pub authority:AuthorityId,pub profile:Uuid,pub author:DeviceId,
 pub edition:Uuid,pub creation:OpId,pub hash:[u8;32],pub format:MediaFormat,
 pub position:MediaPosition,pub signature:[u8;64],
}
fn bad(s:&str)->Error{Error::Invalid(format!("media bookmark: {s}"))}
impl MediaBookmark{
 fn body(&self)->Result<Vec<u8>>{
  if [self.scope.library,self.scope.epoch,self.authority.0,self.profile,self.author.0,self.edition,self.creation.origin].iter().any(Uuid::is_nil)||
   !(1..=MAX_INTEGER).contains(&self.creation.seq)||self.position.revision>=MAX_INTEGER{return Err(bad("identity or revision"));}
  self.position.coordinate.validate(self.format)?;
  let (pos,extent,fingerprint)=match self.position.coordinate{
   MediaCoordinate::Ebook{fingerprint,text_len,byte_offset}=>(byte_offset,text_len,fingerprint),
   MediaCoordinate::Pdf{page,pages}=>(page as u64,pages as u64,[0;32]),
   MediaCoordinate::Audio{position_ms}=>(position_ms,0,[0;32]),
  };
  let mut b=Vec::with_capacity(BOOKMARK_BYTES-64);
  for id in [self.scope.library,self.scope.epoch,self.authority.0,self.profile,self.author.0,self.edition,self.creation.origin]{b.extend_from_slice(id.as_bytes());}
  b.extend_from_slice(&self.creation.seq.to_be_bytes());b.extend_from_slice(&self.hash);b.push(self.format as u8);
  for n in [self.position.revision,pos,extent]{b.extend_from_slice(&n.to_be_bytes());}
  b.extend_from_slice(&fingerprint);Ok(b)
 }
 pub fn message(&self)->Result<Vec<u8>>{let mut b=b"HomeLibrary/media-bookmark/v1\0".to_vec();b.extend(self.body()?);Ok(b)}
 pub fn encode(&self)->Result<Vec<u8>>{let mut b=self.body()?;b.extend_from_slice(&self.signature);Ok(b)}
 pub fn decode(b:&[u8])->Result<Self>{
  if b.len()!=BOOKMARK_BYTES{return Err(bad("packet length"));}
  let uuid=|i:usize|Uuid::from_slice(&b[i..i+16]).map_err(|_|bad("UUID"));
  let n=|i:usize|u64::from_be_bytes(b[i..i+8].try_into().expect("fixed size"));
  let format=match b[152]{2=>MediaFormat::Epub,3=>MediaFormat::Fb2,4=>MediaFormat::Pdf,5=>MediaFormat::Mp3,6=>MediaFormat::M4b,7=>MediaFormat::Ogg,8=>MediaFormat::Flac,9=>MediaFormat::Wav,10=>MediaFormat::M4a,_=>return Err(bad("format"))};
  let pos=n(161);let extent=n(169);let fingerprint:[u8;32]=b[177..209].try_into().expect("fixed size");
  let coordinate=if format.is_ebook(){MediaCoordinate::Ebook{fingerprint,text_len:extent,byte_offset:pos}}
   else if format==MediaFormat::Pdf&&fingerprint==[0;32]{MediaCoordinate::Pdf{page:u32::try_from(pos).map_err(|_|bad("page"))?,pages:u32::try_from(extent).map_err(|_|bad("pages"))?}}
   else if format.is_audio()&&fingerprint==[0;32]&&extent==0{MediaCoordinate::Audio{position_ms:pos}}else{return Err(bad("noncanonical coordinate"));};
  let m=Self{scope:Scope{library:uuid(0)?,epoch:uuid(16)?},authority:AuthorityId(uuid(32)?),profile:uuid(48)?,author:DeviceId(uuid(64)?),
   edition:uuid(80)?,creation:OpId{origin:uuid(96)?,seq:n(112)},hash:b[120..152].try_into().expect("fixed size"),format,
   position:MediaPosition{coordinate,revision:n(153)},signature:b[209..273].try_into().expect("fixed size")};
  m.message()?;Ok(m)
 }
}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct BookmarkReceipt{pub updated:usize,pub unchanged:usize}
