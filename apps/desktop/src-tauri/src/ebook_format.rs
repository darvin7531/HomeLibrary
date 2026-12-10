//! Bounded, plain-text ebook extraction. No HTML renderer, resource fetching,
/// filesystem extraction, external XML entities or active content.
use roxmltree::{Document,Node,ParsingOptions};
use serde::Serialize;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs::File,io::{Read,Seek},path::Path};
use homelibrary_core::{local_media::MAX_EBOOK_TEXT,media::MediaFormat};
use zip::ZipArchive;
type Result<T>=std::result::Result<T,String>;
const MAX_XML:usize=16*1024*1024;
const MAX_INFLATED:usize=64*1024*1024;
const MAX_CHAPTERS:usize=1024;
#[derive(Debug,Clone,Serialize)]
pub(crate) struct Chapter{pub title:String,pub byte_offset:u64}
#[derive(Debug,Clone)]
pub(crate) struct Ebook{pub text:String,pub chapters:Vec<Chapter>,pub fingerprint:[u8;32]}
fn bad(s:&str)->String{format!("Ebook: {s}")}
fn bounded(r:impl Read,limit:usize)->Result<String>{
 let mut bytes=Vec::new();r.take(limit as u64+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
 if bytes.len()>limit{return Err(bad("XML size limit"));}
 String::from_utf8(bytes).map_err(|_|bad("only UTF-8 XML is supported"))
}
fn xml(s:&str)->Result<Document<'_>>{
 Document::parse_with_options(s,ParsingOptions{allow_dtd:false,nodes_limit:200_000,..Default::default()}).map_err(|e|e.to_string())
}
fn named(n:Node<'_,'_>,name:&str)->bool{n.is_element()&&n.tag_name().name()==name}
fn child<'a,'i>(n:Node<'a,'i>,name:&str)->Option<Node<'a,'i>>{n.children().find(|x|named(*x,name))}
fn blocked(n:Node<'_,'_>)->bool{n.is_element()&&matches!(n.tag_name().name(),"script"|"style"|"svg"|"math"|"iframe"|"object"|"audio"|"video"|"binary"|"head"|"nav"|"template")}
fn block(n:Node<'_,'_>)->bool{n.is_element()&&matches!(n.tag_name().name(),"p"|"div"|"section"|"title"|"subtitle"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"li"|"blockquote"|"br"|"empty-line"|"v"|"stanza"|"text-author"|"tr")}
fn render(node:Node<'_,'_>)->Result<String>{
 let mut output=String::new();let mut pending_space=false;
 // Iterative depth-first traversal via sibling/parent links: bounded stack
 // usage even for adversarially deep XML.
 let mut current=node;let mut entering=true;
 loop{
  if entering{
   if blocked(current){entering=false;continue;}
   if block(current)&&!output.is_empty()&&!output.ends_with('\n'){output.push('\n');pending_space=false;}
   if current.is_text(){
    for ch in current.text().unwrap_or("").chars(){
     if ch.is_whitespace(){pending_space=true;continue;}
     if pending_space&&!output.is_empty()&&!output.ends_with('\n'){output.push(' ');}
     pending_space=false;output.push(ch);
     if output.len()>MAX_EBOOK_TEXT as usize{return Err(bad("extracted text limit"));}
    }
   }
   if let Some(first)=current.first_child(){current=first;continue;}
   entering=false;
  }else{
   if !blocked(current)&&block(current)&&!output.is_empty()&&!output.ends_with('\n'){output.push('\n');pending_space=false;}
   if output.len()>MAX_EBOOK_TEXT as usize{return Err(bad("extracted text limit"));}
   if current==node{break;}
   if let Some(next)=current.next_sibling(){current=next;entering=true;}
   else{current=current.parent().ok_or_else(||bad("invalid XML tree"))?;}
  }
 }
 Ok(output.trim().to_owned())
}
fn label(node:Node<'_,'_>,fallback:String)->Result<String>{
 let t=render(node)?;
 let t=t.split_whitespace().collect::<Vec<_>>().join(" ");
 if t.is_empty(){Ok(fallback)}else{Ok(t.chars().take(160).collect())}
}
struct Builder{text:String,chapters:Vec<Chapter>}
impl Builder{
 fn new()->Self{Self{text:String::new(),chapters:Vec::new()}}
 fn add(&mut self,title:String,body:String)->Result<()>{
  if body.is_empty(){return Ok(());}
  if self.chapters.len()>=MAX_CHAPTERS||self.text.len().checked_add(body.len()+2).is_none_or(|n|n>MAX_EBOOK_TEXT as usize){return Err(bad("chapter or text limit"));}
  if !self.text.is_empty(){self.text.push_str("\n\n");}
  self.chapters.push(Chapter{title,byte_offset:self.text.len() as u64});self.text.push_str(&body);Ok(())
 }
 fn finish(self,source_hash:[u8;32])->Result<Ebook>{
  if self.text.is_empty(){return Err(bad("no readable text"));}
  let mut h=Sha256::new();h.update(b"HomeLibrary/ebook/plain-v1\0");h.update(source_hash);
  for chapter in &self.chapters{h.update(chapter.byte_offset.to_be_bytes());h.update((chapter.title.len() as u64).to_be_bytes());h.update(chapter.title.as_bytes());}
  h.update((self.text.len() as u64).to_be_bytes());h.update(self.text.as_bytes());
  Ok(Ebook{text:self.text,chapters:self.chapters,fingerprint:h.finalize().into()})
 }
}
fn fb2(s:&str,b:&mut Builder)->Result<()>{
 let d=xml(s)?;let root=d.root_element();
 if !named(root,"FictionBook"){return Err(bad("not FB2"));}
 for body in root.children().filter(|n|named(*n,"body")){
  let sections:Vec<_>=body.children().filter(|n|named(*n,"section")).collect();
  if sections.is_empty(){b.add(format!("Раздел {}",b.chapters.len()+1),render(body)?)?;}
  else{
   // Preserve body-level title/epigraph or paragraphs before first section.
   let mut prelude=String::new();
   for n in body.children().take_while(|n|!named(*n,"section")){
    let t=render(n)?;if !t.is_empty(){if prelude.len()+t.len()+1>MAX_EBOOK_TEXT as usize{return Err(bad("text limit"));}prelude.push_str(&t);prelude.push('\n');}
   }
   b.add(format!("Раздел {}",b.chapters.len()+1),prelude.trim().to_owned())?;
   for section in sections{
    let fallback=format!("Глава {}",b.chapters.len()+1);
    let title=child(section,"title").map(|n|label(n,fallback.clone())).transpose()?.unwrap_or(fallback);
    b.add(title,render(section)?)?;
   }
  }
 }
 Ok(())
}
// Decode only archive-relative paths. Never use them on the filesystem.
fn resolve(base:&str,href:&str)->Result<String>{
 let raw=href.split('#').next().unwrap_or("");let mut decoded=Vec::new();let mut i=0;
 let input=raw.as_bytes();
 while i<input.len(){
  if input[i]==b'%'{
   let hex=input.get(i+1..i+3).ok_or_else(||bad("invalid href encoding"))?;
   let s=std::str::from_utf8(hex).map_err(|_|bad("invalid href encoding"))?;
   decoded.push(u8::from_str_radix(s,16).map_err(|_|bad("invalid href encoding"))?);i+=3;
  }else{decoded.push(input[i]);i+=1;}
 }
 let href=String::from_utf8(decoded).map_err(|_|bad("non-UTF8 href"))?;
 if href.is_empty()||href.starts_with('/')||href.contains(['\\',':','?','\0']){return Err(bad("external or invalid href"));}
 let mut parts:Vec<&str>=base.rsplit_once('/').map(|(dir,_)|dir.split('/').collect()).unwrap_or_default();
 for part in href.split('/'){match part{""|"."=>{},".."=>{if parts.pop().is_none(){return Err(bad("archive traversal"));}},_=>parts.push(part)}}
 if parts.is_empty(){return Err(bad("empty archive path"));}Ok(parts.join("/"))
}
fn entry<R:Read+Seek>(zip:&mut ZipArchive<R>,name:&str,budget:&mut usize)->Result<String>{
 let file=zip.by_name(name).map_err(|e|e.to_string())?;
 let limit=MAX_XML.min(*budget);
 if file.size()>limit as u64||file.is_dir(){return Err(bad("archive entry limit"));}
 let size=file.size();let s=bounded(file,limit)?;
 if s.len() as u64!=size{return Err(bad("archive length mismatch"));}
 *budget-=s.len();Ok(s)
}
fn epub<R:Read+Seek>(input:R,b:&mut Builder)->Result<()>{
 let mut zip=ZipArchive::new(input).map_err(|e|e.to_string())?;
 if zip.len()>4096{return Err(bad("archive entry count"));}
 let mut names=BTreeSet::new();
 for name in zip.file_names(){if !names.insert(name.to_owned()){return Err(bad("duplicate archive member"));}}
 let mut budget=MAX_INFLATED;
 let container=entry(&mut zip,"META-INF/container.xml",&mut budget)?;
 let c=xml(&container)?;
 let rootfile=c.descendants().find(|n|named(*n,"rootfile")).and_then(|n|n.attribute("full-path")).ok_or_else(||bad("missing package"))?;
 let package_path=resolve("",rootfile)?;
 let package=entry(&mut zip,&package_path,&mut budget)?;
 let p=xml(&package)?;let root=p.root_element();
 if !named(root,"package"){return Err(bad("invalid package"));}
 let manifest=child(root,"manifest").ok_or_else(||bad("missing manifest"))?;
 let spine=child(root,"spine").ok_or_else(||bad("missing spine"))?;
 let mut items=BTreeMap::new();
 for n in manifest.children().filter(|n|named(*n,"item")){
  let id=n.attribute("id").ok_or_else(||bad("manifest id"))?;
  if items.insert(id,(n.attribute("href").unwrap_or(""),n.attribute("media-type").unwrap_or(""))).is_some(){return Err(bad("duplicate manifest id"));}
 }
 let mut count=0;
 for n in spine.children().filter(|n|named(*n,"itemref")){
  count+=1;if count>MAX_CHAPTERS{return Err(bad("spine limit"));}
  if n.attribute("linear")==Some("no"){continue;}
  let id=n.attribute("idref").ok_or_else(||bad("spine idref"))?;
  let (href,kind)=items.get(id).ok_or_else(||bad("unresolved spine item"))?;
  if *kind!="application/xhtml+xml"&&*kind!="text/html"{return Err(bad("unsupported spine media type"));}
  let path=resolve(&package_path,href)?;
  let text=entry(&mut zip,&path,&mut budget)?;
  let d=xml(&text)?;let body=d.descendants().find(|n|named(*n,"body")).ok_or_else(||bad("missing XHTML body"))?;
  let fallback=format!("Глава {}",b.chapters.len()+1);
  let title=body.descendants().find(|n|n.is_element()&&matches!(n.tag_name().name(),"h1"|"h2"|"h3"))
   .map(|n|label(n,fallback.clone())).transpose()?.unwrap_or(fallback);
  b.add(title,render(body)?)?;
 }
 Ok(())
}
pub(crate) fn read(path:&Path,format:MediaFormat,hash:[u8;32])->Result<Ebook>{
 let file=File::open(path).map_err(|e|e.to_string())?;let mut b=Builder::new();
 match format{MediaFormat::Fb2=>fb2(&bounded(file,MAX_XML)?,&mut b)?,MediaFormat::Epub=>epub(file,&mut b)?,_=>return Err(bad("unsupported reader format"))}
 b.finish(hash)
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn fb2_chapters_and_no_active_content(){
  let mut b=Builder::new();
  fb2("<FictionBook><body><section><title><p>Первая</p></title><p>Привет <emphasis>мир</emphasis>.</p><script>hidden</script></section><section><title>Two</title><p>🙂</p></section></body></FictionBook>",&mut b).unwrap();
  let e=b.finish([1;32]).unwrap();assert_eq!(e.chapters.len(),2);assert!(e.text.contains("Привет мир."));assert!(!e.text.contains("hidden"));assert!(e.text.is_char_boundary(e.chapters[1].byte_offset as usize));
  assert!(xml("<!DOCTYPE x [<!ENTITY z SYSTEM 'file:///etc/passwd'>]><x>&z;</x>").is_err());
 }
 #[test]fn relative_archive_paths(){
  assert_eq!(resolve("OPS/book.opf","Text/a%20b.xhtml#c").unwrap(),"OPS/Text/a b.xhtml");
  assert!(resolve("OPS/book.opf","../../bad").is_err());assert!(resolve("","https://bad").is_err());
 }
 #[test]fn epub_spine_order_and_text(){
  use std::io::{Cursor,Write};
  let mut w=zip::ZipWriter::new(Cursor::new(Vec::new()));
  for (name,content) in [
   ("META-INF/container.xml","<container><rootfiles><rootfile full-path='OPS/book.opf'/></rootfiles></container>"),
   ("OPS/book.opf","<package><manifest><item id='a' href='a.xhtml' media-type='application/xhtml+xml'/><item id='b' href='b.xhtml' media-type='application/xhtml+xml'/></manifest><spine><itemref idref='b'/><itemref idref='a'/></spine></package>"),
   ("OPS/a.xhtml","<html><body><h1>A</h1><p>First</p></body></html>"),
   ("OPS/b.xhtml","<html><body><h1>B</h1><p>Second</p><script>bad</script></body></html>")]{
    w.start_file(name,zip::write::SimpleFileOptions::default()).unwrap();w.write_all(content.as_bytes()).unwrap();
   }
   let mut b=Builder::new();epub(w.finish().unwrap(),&mut b).unwrap();
   let e=b.finish([2;32]).unwrap();assert_eq!(e.chapters[0].title,"B");assert_eq!(e.chapters[1].title,"A");assert!(!e.text.contains("bad"));
 }
}
