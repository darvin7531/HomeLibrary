use super::{LanPeer,LanClientTls,LanEndpoint,invalid,tls_error,read_frame,write_frame,BOOKMARK_LIST,BOOKMARK_PAGE,BOOKMARK_PUSH,BOOKMARK_STORED};
use crate::{Result,replication::DeviceId,media_bookmark::{MediaBookmark,BookmarkReceipt,BOOKMARK_BYTES,BOOKMARK_PAGE_LIMIT}};
use uuid::Uuid;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub struct BookmarkSyncReport{pub received:BookmarkReceipt,pub sent:BookmarkReceipt}
pub(super) fn encode(kind:u8,page:&[MediaBookmark])->Result<Vec<u8>>{
 if page.len()>BOOKMARK_PAGE_LIMIT{return Err(invalid("bookmark page size"));}
 let mut b=vec![kind];b.extend_from_slice(&(page.len() as u16).to_be_bytes());
 for p in page{b.extend_from_slice(&p.encode()?);}Ok(b)
}
pub(super) fn decode(raw:&[u8],kind:u8,limit:usize,author:DeviceId,after:Uuid)->Result<Vec<MediaBookmark>>{
 if raw.len()<3||raw[0]!=kind{return Err(invalid("bookmark response type"));}
 let n=u16::from_be_bytes([raw[1],raw[2]]) as usize;
 if n>limit||n>BOOKMARK_PAGE_LIMIT||raw.len()!=3+n*BOOKMARK_BYTES{return Err(invalid("bookmark response count"));}
 let mut cursor=after;let mut out=Vec::with_capacity(n);
 for chunk in raw[3..].chunks_exact(BOOKMARK_BYTES){
  let p=MediaBookmark::decode(chunk)?;
  if p.author!=author||p.edition<=cursor{return Err(invalid("bookmark page author/order"));}
  cursor=p.edition;out.push(p);
 }Ok(out)
}
impl LanPeer{
 pub fn fetch_bookmark_page(&self,tls:&LanClientTls,endpoint:&LanEndpoint,after:Uuid,limit:usize)->Result<Vec<MediaBookmark>>{
  if !(1..=BOOKMARK_PAGE_LIMIT).contains(&limit){return Err(invalid("bookmark page limit"));}
  let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
  let mut req=vec![BOOKMARK_LIST];req.extend_from_slice(after.as_bytes());req.extend_from_slice(&(limit as u16).to_be_bytes());write_frame(&mut stream,&req)?;
  decode(&read_frame(&mut stream,3+limit*BOOKMARK_BYTES)?,BOOKMARK_PAGE,limit,endpoint.device,after)
 }
 pub fn push_bookmarks(&self,tls:&LanClientTls,endpoint:&LanEndpoint,packets:&[MediaBookmark])->Result<BookmarkReceipt>{
  if packets.is_empty(){return Err(invalid("empty bookmark batch"));}
  let req=encode(BOOKMARK_PUSH,packets)?;
  decode(&req,BOOKMARK_PUSH,BOOKMARK_PAGE_LIMIT,self.device,Uuid::nil())?;
  let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
  write_frame(&mut stream,&req)?;
  let raw=read_frame(&mut stream,5)?;
  if raw.len()!=5||raw[0]!=BOOKMARK_STORED{return Err(invalid("bookmark receipt type"));}
  let updated=u16::from_be_bytes(raw[1..3].try_into().map_err(tls_error)?) as usize;
  let unchanged=u16::from_be_bytes(raw[3..5].try_into().map_err(tls_error)?) as usize;
  if updated+unchanged!=packets.len(){return Err(invalid("bookmark receipt count"));}Ok(BookmarkReceipt{updated,unchanged})
 }
 pub fn sync_bookmarks(&self,tls:&LanClientTls,endpoint:&LanEndpoint)->Result<BookmarkSyncReport>{
  self.sync_bookmarks_until(tls,endpoint,&||false)
 }
 pub(super) fn sync_bookmarks_until(&self,tls:&LanClientTls,endpoint:&LanEndpoint,stop:&impl Fn()->bool)->Result<BookmarkSyncReport>{
  let mut result=BookmarkSyncReport::default();
  for pulling in [true,false]{
   let mut cursor=Uuid::nil();let mut seen=0;
   loop{
    if stop(){return Err(invalid("bookmark sync cancelled"));}
    let page=if pulling{self.fetch_bookmark_page(tls,endpoint,cursor,BOOKMARK_PAGE_LIMIT)?}
     else{self.runtime.media_bookmark_page(self.anchor.clone(),self.device,cursor,BOOKMARK_PAGE_LIMIT)?.wait()?};
    if page.is_empty(){break;}
    seen+=page.len();if seen>crate::catalog::MAX_CATALOG_FACTS{return Err(invalid("bookmark inventory capacity"));}
    cursor=page.last().ok_or_else(||invalid("bookmark page"))?.edition;
    let receipt=if pulling{self.runtime.receive_media_bookmarks(self.anchor.clone(),endpoint.device,page)?.wait()?}
     else{self.push_bookmarks(tls,endpoint,&page)?};
    let total=if pulling{&mut result.received}else{&mut result.sent};
    total.updated+=receipt.updated;total.unchanged+=receipt.unchanged;
   }
  }Ok(result)
 }
}
