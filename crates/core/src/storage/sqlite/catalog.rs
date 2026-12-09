use super::Db;
use crate::{Book, Error, Result};
use rusqlite::{OptionalExtension, Row};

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

    pub(crate) fn get(&self, id: &str) -> Result<Book> {
        self.conn.query_row(&format!("{SELECT} WHERE e.id=?1"), [id], book)
            .optional()?.ok_or_else(|| Error::NotFound(id.into()))
    }

}
