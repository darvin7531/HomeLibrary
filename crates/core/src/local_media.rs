//! Local-only generic media records. Enrollment is not a prerequisite.
use crate::{Error,Result,media::{MediaFormat,MAX_MEDIA_BYTES}};
use uuid::Uuid;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LocalMedia {pub id:Uuid,pub title:String,pub format:MediaFormat,pub hash:[u8;32],pub bytes:u64,pub position_ms:u64,pub revision:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LocalMediaPage {pub items:Vec<LocalMedia>,pub next:Option<Uuid>}
impl MediaFormat{
 pub fn from_extension(ext:&str)->Result<Self>{match ext.to_ascii_lowercase().as_str(){
 "txt"=>Ok(Self::Txt),"epub"=>Ok(Self::Epub),"fb2"=>Ok(Self::Fb2),"pdf"=>Ok(Self::Pdf),"mp3"=>Ok(Self::Mp3),"m4b"=>Ok(Self::M4b),"ogg"=>Ok(Self::Ogg),"flac"=>Ok(Self::Flac),"wav"=>Ok(Self::Wav),"m4a"=>Ok(Self::M4a),_=>Err(Error::Invalid("unsupported format".into()))}}
 pub fn extension(self)->&'static str{match self{Self::Txt=>"txt",Self::Epub=>"epub",Self::Fb2=>"fb2",Self::Pdf=>"pdf",Self::Mp3=>"mp3",Self::M4b=>"m4b",Self::Ogg=>"ogg",Self::Flac=>"flac",Self::Wav=>"wav",Self::M4a=>"m4a"}}
 pub fn is_audio(self)->bool{matches!(self,Self::Mp3|Self::M4b|Self::Ogg|Self::Flac|Self::Wav|Self::M4a)}
}
pub(crate) fn validate_item(m:&LocalMedia)->Result<()>{
 if m.id.is_nil()||m.title.trim().is_empty()||m.title.len()>1024||!(1..=MAX_MEDIA_BYTES).contains(&m.bytes)||m.position_ms>i64::MAX as u64||m.revision>i64::MAX as u64{return Err(Error::Integrity("invalid local media record".into()));}Ok(())
}

/// Local extracted-text coordinate; parser identity is covered by fingerprint.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct EbookCheckpoint{pub fingerprint:[u8;32],pub text_len:u64,pub byte_offset:u64,pub revision:u64}
pub const MAX_EBOOK_TEXT:u64=16*1024*1024;
impl MediaFormat{
 pub fn is_ebook(self)->bool{matches!(self,Self::Epub|Self::Fb2)}
}
pub(crate) fn check_ebook(p:&EbookCheckpoint)->Result<()>{
 if !(1..=MAX_EBOOK_TEXT).contains(&p.text_len)||p.byte_offset>p.text_len||p.revision>=i64::MAX as u64{
  return Err(Error::Invalid("invalid ebook checkpoint bounds".into()));
 }Ok(())
}

/// PDF page coordinate (one-based), bound to immutable imported object.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct PdfCheckpoint{pub page:u32,pub pages:u32,pub revision:u64}
pub const MAX_PDF_PAGES:u32=10000;
pub(crate) fn check_pdf(p:&PdfCheckpoint)->Result<()>{
 if !(1..=MAX_PDF_PAGES).contains(&p.pages)||!(1..=p.pages).contains(&p.page)||p.revision>=i64::MAX as u64{
  return Err(Error::Invalid("invalid PDF page coordinate".into()));
 }Ok(())
}

/// User-editable local bibliographic metadata, independent of reading checkpoints.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct MediaMetadata{pub title:String,pub author:String,pub description:String,pub revision:u64}
impl MediaMetadata{
 pub(crate) fn checked(mut self)->Result<Self>{
  self.title=self.title.trim().to_owned();self.author=self.author.trim().to_owned();self.description=self.description.trim().to_owned();
  if self.title.is_empty()||self.title.len()>1024||self.author.len()>1024||self.description.len()>16384||
     self.title.chars().chain(self.author.chars()).any(char::is_control)||
     self.description.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))||self.revision>=i64::MAX as u64{
   return Err(Error::Invalid("invalid media metadata bounds".into()));
  }Ok(self)
 }
}


/// Local ordered audiobook: immutable chapter membership and mutable cursor.
/// Each chapter is an existing local audio edition with its own checkpoint.
pub const MAX_AUDIO_CHAPTERS:usize=512;
pub const MAX_AUDIOBOOK_PAGE:usize=32;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Audiobook{
 pub id:Uuid,pub title:String,pub chapters:Vec<LocalMedia>,pub current:u32,pub revision:u64
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AudiobookPage{pub items:Vec<Audiobook>,pub next:Option<Uuid>}
pub(crate) fn check_audiobook(title:&str,ids:&[Uuid])->Result<()>{
 if title.trim()!=title||title.is_empty()||title.len()>1024||title.chars().any(char::is_control)
  ||!(2..=MAX_AUDIO_CHAPTERS).contains(&ids.len())||ids.iter().any(Uuid::is_nil){
  return Err(Error::Invalid("invalid audiobook title or chapter count".into()));
 }
 let unique:std::collections::HashSet<_>=ids.iter().collect();
 if unique.len()!=ids.len(){return Err(Error::Invalid("duplicate audiobook chapter".into()));}
 Ok(())
}

 
/// Local bibliographic grouping, independent from signed metadata and playback.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaSeries {
    pub series: String,
    pub volume: Option<u32>,
    pub revision: u64,
}
impl MediaSeries {
    pub(crate) fn checked(mut self) -> Result<Self> {
        self.series = self.series.trim().to_owned();
        if self.series.len() > 1024 || self.series.chars().any(char::is_control)
            || self.volume.is_some_and(|v| v == 0 || v > 100_000)
            || (self.series.is_empty() && self.volume.is_some())
            || self.revision >= i64::MAX as u64
        {
            return Err(Error::Invalid("invalid media series or volume".into()));
        }
        Ok(self)
    }
}

/// The three independent local catalogue identity namespaces.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SeriesKind { Media, Txt, Audiobook }

/// Local user labels. Canonical lowercase, sorted, unique, independently
/// revisioned; empty sets retain their revision to prevent stale revival.
#[derive(Debug,Clone,PartialEq,Eq,Default)]
pub struct CatalogTags {pub tags:Vec<String>,pub revision:u64}
impl CatalogTags{
 pub(crate) fn checked(mut self)->Result<Self>{
  if self.tags.len()>32||self.revision>=i64::MAX as u64{return Err(Error::Invalid("catalog tags bounds".into()));}
  for tag in &mut self.tags{
   *tag=tag.trim().to_lowercase();
   if tag.is_empty()||tag.len()>128||tag.chars().any(|c|c.is_control()||c==',' ){
    return Err(Error::Invalid("invalid tag".into()));
   }
  }
  self.tags.sort();self.tags.dedup();Ok(self)
 }
 pub(crate) fn decode(raw:String,revision:u64)->Result<Self>{
  if raw.len()>32*128+31{return Err(Error::Integrity("stored catalog tags exceed bounds".into()));}
  let tags=if raw.is_empty(){Vec::new()}else{raw.split(',').map(str::to_owned).collect()};
  let value=Self{tags,revision};
  if revision==0||value.clone().checked()?!=value{return Err(Error::Integrity("noncanonical catalog tags".into()));}
  Ok(value)
 }
}

/// Local collections are named, revisioned sets of typed catalogue identities.
pub const MAX_COLLECTIONS:usize=128;
pub const MAX_COLLECTION_MEMBERS:usize=512;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CollectionMember{pub kind:SeriesKind,pub id:Uuid}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Collection{pub id:Uuid,pub name:String,pub revision:u64,pub members:Vec<CollectionMember>}
pub(crate) fn collection_name(name:&str)->Result<String>{
 let name=name.trim();
 if name.is_empty()||name.len()>256||name.chars().any(char::is_control){return Err(Error::Invalid("invalid collection name".into()));}
 Ok(name.to_owned())
}
impl SeriesKind{
 pub(crate) fn from_label(s:&str)->Result<Self>{match s{"txt"=>Ok(Self::Txt),"media"=>Ok(Self::Media),"audiobook"=>Ok(Self::Audiobook),_=>Err(Error::Invalid("unknown catalogue identity kind".into()))}}
}
