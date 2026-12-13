//! Local observation summaries; not canonical signed journal evidence.
use crate::{Book,Error,Result,history::Interval};
use uuid::Uuid;
pub const MAX_TXT_SESSIONS:usize=4096;
pub const MAX_ACTIVITY_SPANS:usize=1024;
const MAX_ACTIVE_MS:u64=7*24*60*60*1000;
const MAX_SAMPLE_MS:u64=15_000;
const MAX_SAMPLE_SPANS:usize=64;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct TxtActivity{
 pub id:Uuid,pub edition:Uuid,pub opened_at:u64,pub opened_offset:u64,
 pub active_ms:u64,pub revision:u64,pub spans:Vec<Interval>,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ActivitySample{pub expected_revision:u64,pub active_ms:u64,pub spans:Vec<Interval>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ActivityCursor{pub opened_at:u64,pub id:Uuid}
#[derive(Debug,Clone)]
pub struct ActivityEntry{pub session:TxtActivity,pub book:Book,pub pass_no:u32}
#[derive(Debug,Clone)]
pub struct ActivityPage{pub entries:Vec<ActivityEntry>,pub next:Option<ActivityCursor>}
fn invalid(reason:&str)->Error{Error::Invalid(reason.into())}
impl ActivitySample{
 pub(crate) fn check(&self)->Result<()>{
  if self.expected_revision>=i64::MAX as u64||self.active_ms==0||self.active_ms>MAX_SAMPLE_MS||self.spans.len()>MAX_SAMPLE_SPANS||
   self.spans.iter().any(|s|s.start>=s.end||s.end>i64::MAX as u64){return Err(invalid("invalid activity sample"));}
  Ok(())
 }
}
impl TxtActivity{
 pub(crate) fn check(&self)->Result<()>{
  if self.id.is_nil()||self.edition.is_nil()||self.opened_at>i64::MAX as u64||self.opened_offset>i64::MAX as u64||
   self.active_ms>MAX_ACTIVE_MS||self.revision>=i64::MAX as u64||self.spans.len()>MAX_ACTIVITY_SPANS||
   self.spans.iter().any(|s|s.start>=s.end||s.end>i64::MAX as u64)||
   self.spans.windows(2).any(|p|p[0].end>=p[1].start)||
   (self.revision==0&&(self.active_ms!=0||!self.spans.is_empty()))||
   (self.revision>0&&(self.active_ms<self.revision||self.active_ms>self.revision.saturating_mul(MAX_SAMPLE_MS))){
   return Err(invalid("invalid TXT activity summary"));
  }Ok(())
 }
 pub(crate) fn check_boundaries(&self,text:&str)->Result<()>{
  self.check()?;
  let boundary=|offset:u64|usize::try_from(offset).ok().is_some_and(|n|text.is_char_boundary(n));
  if !boundary(self.opened_offset)||self.spans.iter().any(|s|!boundary(s.start)||!boundary(s.end)){return Err(invalid("activity offset not a verified UTF-8 boundary"));}
  Ok(())
 }
 pub fn covered_bytes(&self)->u64{self.spans.iter().map(|s|s.end-s.start).sum()}
 pub(crate) fn apply(mut self,sample:ActivitySample)->Result<Self>{
  sample.check()?;self.check()?;
  if sample.expected_revision!=self.revision{return Err(Error::Conflict{expected:sample.expected_revision as i64,actual:self.revision as i64});}
  self.active_ms=self.active_ms.checked_add(sample.active_ms).ok_or_else(||invalid("activity duration exhausted"))?;
  self.revision+=1;
  self.spans.extend(sample.spans);self.spans.sort_unstable();
  let mut merged:Vec<Interval>=Vec::new();
  for s in self.spans{
   if let Some(last)=merged.last_mut()&&s.start<=last.end{last.end=last.end.max(s.end);}
   else{merged.push(s);}
  }
  self.spans=merged;self.check()?;Ok(self)
 }
 pub(crate) fn encode_spans(&self)->String{self.spans.iter().map(|s|format!("{}:{}",s.start,s.end)).collect::<Vec<_>>().join(",")}
 pub(crate) fn decode_spans(raw:&str)->Result<Vec<Interval>>{
  if raw.len()>MAX_ACTIVITY_SPANS*40{return Err(invalid("activity span encoding limit"));}
  if raw.is_empty(){return Ok(Vec::new());}
  let mut spans=Vec::new();
  for part in raw.split(','){
   if spans.len()==MAX_ACTIVITY_SPANS{return Err(invalid("activity span count limit"));}
   let (a,b)=part.split_once(':').ok_or_else(||invalid("invalid activity span"))?;
   let start=a.parse::<u64>().map_err(|_|invalid("invalid activity start"))?;
   let end=b.parse::<u64>().map_err(|_|invalid("invalid activity end"))?;
   if format!("{start}:{end}")!=part{return Err(invalid("noncanonical activity span"));}
   spans.push(Interval{start,end});
  }Ok(spans)
 }
}

/// Local native audio observations, in media milliseconds, never byte offsets.
pub const MAX_AUDIO_SESSIONS:usize=4096;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AudioActivity{
 pub session:TxtActivity,
 pub duration_ms:u64,
 pub group:Option<Uuid>,
}
#[derive(Debug,Clone)]
pub struct AudioActivityEntry{pub activity:AudioActivity,pub item:crate::local_media::LocalMedia,pub group_title:Option<String>}
#[derive(Debug,Clone)]
pub struct AudioActivityPage{pub entries:Vec<AudioActivityEntry>,pub next:Option<ActivityCursor>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct PlayedInterval{pub start:u64,pub end:u64,pub elapsed_ms:u64,pub speed_percent:u64}
impl PlayedInterval{
 pub fn check(&self)->Result<()>{
  if self.start>=self.end||self.end>i64::MAX as u64||!(100..=4000).contains(&self.elapsed_ms)||
   ![50,75,100,125,150,175,200,250,300].contains(&self.speed_percent){
   return Err(invalid("invalid played interval"));
  }
  let expected=self.elapsed_ms*self.speed_percent/100;
  let actual=self.end-self.start;
  // Conservative clock/decoder jitter allowance. Discontinuities must
  // separately reset the producer; a plausible delta is not enough.
  if actual.abs_diff(expected)>250.max(expected/5){return Err(invalid("noncontinuous audio observation"));}
  Ok(())
 }
}
impl AudioActivity{
 pub(crate) fn check(&self)->Result<()>{
  self.session.check()?;
  if self.duration_ms==0||self.duration_ms>i64::MAX as u64||self.group.is_some_and(|g|g.is_nil())||
   self.session.opened_offset>self.duration_ms||self.session.spans.iter().any(|s|s.end>self.duration_ms){
   return Err(invalid("audio observation coordinate out of bounds"));
  }Ok(())
 }
 pub fn covered_ms(&self)->u64{self.session.covered_bytes()}
}

/// The source digest binds all document observations to an exact edition.
/// Ebook coordinates additionally bind the native normalization version.
/// PDF intervals are zero-based page indices, not bytes or text coverage.
pub const MAX_DOCUMENT_SESSIONS:usize=4096;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum DocumentSpace{
 Ebook{fingerprint:[u8;32],text_len:u64},
 Pdf{pages:u32},
}
impl DocumentSpace{
 pub fn total(self)->u64{match self{Self::Ebook{text_len,..}=>text_len,Self::Pdf{pages}=>pages as u64}}
 pub(crate) fn check(self)->Result<()>{
  match self{
   Self::Ebook{text_len,..} if (1..=crate::local_media::MAX_EBOOK_TEXT).contains(&text_len)=>Ok(()),
   Self::Pdf{pages} if (1..=crate::local_media::MAX_PDF_PAGES).contains(&pages)=>Ok(()),
   _=>Err(invalid("invalid document activity coordinate")),
  }
 }
 pub(crate) fn matches_format(self,format:crate::media::MediaFormat)->bool{
  match self{Self::Ebook{..}=>format.is_ebook(),Self::Pdf{..}=>format==crate::media::MediaFormat::Pdf}
 }
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct DocumentActivity{pub session:TxtActivity,pub source_hash:[u8;32],pub space:DocumentSpace}
impl DocumentActivity{
 pub(crate) fn check(&self)->Result<()>{
  self.session.check()?;self.space.check()?;
  if self.session.opened_offset>self.space.total()||self.session.spans.iter().any(|s|s.end>self.space.total())||
     (matches!(self.space,DocumentSpace::Pdf{..})&&self.session.opened_offset>=self.space.total()){
   return Err(invalid("document activity out of bounds"));
  }Ok(())
 }
 pub fn covered_units(&self)->u64{self.session.covered_bytes()}
}
#[derive(Debug,Clone)]
pub struct DocumentActivityEntry{pub activity:DocumentActivity,pub item:crate::local_media::LocalMedia,pub pass_no:u32}
#[derive(Debug,Clone)]
pub struct DocumentActivityPage{pub entries:Vec<DocumentActivityEntry>,pub next:Option<ActivityCursor>}
