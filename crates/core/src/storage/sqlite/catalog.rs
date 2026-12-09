use super::Db;
use crate::{Book, BookCursor, BookPage, Error, Result};
use rusqlite::{OptionalExtension, Row, params};

pub(super) const SELECT: &str = "SELECT e.id,w.title,a.hash,a.bytes FROM edition e JOIN work w ON w.id=e.work_id JOIN asset a ON a.hash=e.asset_hash";

pub(super) fn book(row: &Row<'_>) -> rusqlite::Result<Book> {
    Ok(Book { edition_id: row.get(0)?, title: row.get(1)?, hash: row.get(2)?, bytes: row.get(3)? })
}

impl Db {
    pub(crate) fn list(&self) -> Result<Vec<Book>> {
        let mut stmt = self.conn.prepare(&format!("{SELECT} ORDER BY w.title,e.id"))?;
        let rows = stmt.query_map([], book)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn list_page(&self, after: Option<&BookCursor>, limit: usize) -> Result<BookPage> {
        // A composite cursor prevents omission of editions sharing a title.
        // LIMIT bounds returned rows, not necessarily SQLite's scan/sort work.
        let mut books = if let Some(cursor) = after {
            let mut stmt = self.conn.prepare(&format!(
                "{SELECT} WHERE (w.title,e.id) > (?1,?2) ORDER BY w.title,e.id LIMIT ?3"
            ))?;
            stmt.query_map(params![cursor.title,cursor.edition_id,(limit+1) as i64], book)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut stmt = self.conn.prepare(&format!(
                "{SELECT} ORDER BY w.title,e.id LIMIT ?1"
            ))?;
            stmt.query_map([(limit+1) as i64],book)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let more = books.len()>limit;
        if more { books.pop(); }
        let next_after = if more {
            books.last().map(|b| BookCursor { title:b.title.clone(), edition_id:b.edition_id.clone() })
        } else { None };
        Ok(BookPage { books, next_after })
    }

    pub(crate) fn get(&self, id: &str) -> Result<Book> {
        self.conn.query_row(&format!("{SELECT} WHERE e.id=?1"), [id], book)
            .optional()?.ok_or_else(|| Error::NotFound(id.into()))
    }

}
