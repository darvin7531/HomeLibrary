//! Bounded local catalogue search; the cursor advances over scanned rows,
//! including pages with no matches. No new index or schema is required.
use super::Library;
use crate::{BookCursor, BookPage, Error, Result, local_media::{LocalMediaPage, AudiobookPage, SeriesKind}, storage::local_media::LocalIndex};
use uuid::Uuid;

fn needle(query: &str) -> Result<String> {
    let value = query.trim();
    if value.is_empty() || value.len() > 1024 {
        return Err(Error::Invalid("catalog search query must be 1..=1024 bytes".into()));
    }
    Ok(value.to_lowercase())
}

fn contains(value: &str, query: &str) -> bool {
    // tag: is an explicit exact label filter, not a title substring.
    !query.starts_with("collection:") && !query.starts_with("tag:") && value.to_lowercase().contains(query)
}
fn collection_filter(index:&LocalIndex,q:&str)->Result<Option<crate::local_media::Collection>>{
 q.strip_prefix("collection:").map(|raw|{
  let id=Uuid::parse_str(raw).map_err(|_|Error::Invalid("invalid collection search ID".into()))?;
  index.collection(id)
 }).transpose()
}
fn matches_tags(index:&LocalIndex,kind:SeriesKind,id:Uuid,q:&str,collection:Option<&crate::local_media::Collection>)->Result<bool>{
 if let Some(collection)=collection{return Ok(collection.members.iter().any(|m|m.kind==kind&&m.id==id));}
 let tags=index.catalog_tags(kind,id)?;
 Ok(if let Some(tag)=q.strip_prefix("tag:"){tags.tags.iter().any(|t|t==tag)}else{tags.tags.iter().any(|t|t.contains(q))})
}

impl Library {
    /// Each request scans only one existing bounded page. Continue even
    /// when the returned result list is empty if the cursor is present.
    pub fn search_txt_page(&self, query: &str, after: Option<&BookCursor>, limit: usize) -> Result<BookPage> {
        let q = needle(query)?;
        let mut page = self.list_page(after, limit)?;
        if !self.root.join("local-media.db").try_exists()? {
            page.books.retain(|book| contains(&book.title, &q));
        } else {
            let index = LocalIndex::open(&self.root)?;
        let collection=collection_filter(&index,&q)?;
            let mut matches = Vec::new();
            for book in page.books {
                let id = Uuid::parse_str(&book.edition_id).map_err(|_|Error::Integrity("invalid TXT edition ID".into()))?;
                let matched=if collection.is_some(){matches_tags(&index,SeriesKind::Txt,id,&q,collection.as_ref())?}
                else{contains(&book.title,&q) || contains(&index.catalog_series(SeriesKind::Txt,id)?.series,&q) || matches_tags(&index,SeriesKind::Txt,id,&q,None)?};
                if matched { matches.push(book); }
            }
            page.books=matches;
        }
        Ok(page)
    }

    pub fn search_media_page(&self, query: &str, after: Uuid, limit: usize) -> Result<LocalMediaPage> {
        let q = needle(query)?;
        if !self.root.join("local-media.db").try_exists()? {
            return self.local_media_page(after, limit);
        }
        let index = LocalIndex::open(&self.root)?;
        let collection=collection_filter(&index,&q)?;
        let mut page = index.page(after, limit)?;
        let mut matches = Vec::new();
        for item in page.items {
            let matched=if collection.is_some(){matches_tags(&index,SeriesKind::Media,item.id,&q,collection.as_ref())?}
            else{contains(&item.title, &q) || contains(&index.metadata(item.id)?.author, &q) || contains(&index.series(item.id)?.series, &q) || matches_tags(&index,SeriesKind::Media,item.id,&q,None)?};
            if matched {
                matches.push(item);
            }
        }
        page.items = matches;
        Ok(page)
    }

    pub fn search_audiobook_page(&self, query: &str, after: Uuid, limit: usize) -> Result<AudiobookPage> {
        let q = needle(query)?;
        let mut page = self.audiobook_page(after, limit)?;
        if page.items.is_empty(){return Ok(page);}
        let index=LocalIndex::open(&self.root)?;
        let collection=collection_filter(&index,&q)?;
        let mut matches=Vec::new();
        for book in page.items {
            let matched=if collection.is_some(){matches_tags(&index,SeriesKind::Audiobook,book.id,&q,collection.as_ref())?}
            else{contains(&book.title,&q) || contains(&index.catalog_series(SeriesKind::Audiobook,book.id)?.series,&q) || matches_tags(&index,SeriesKind::Audiobook,book.id,&q,None)?};
            if matched { matches.push(book); }
        }
        page.items=matches;
        Ok(page)
    }
}
