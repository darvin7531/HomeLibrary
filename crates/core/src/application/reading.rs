use super::Library;
use crate::{Book, Result, Verification, storage::cas::Cas};

// Immutable object reads only; no database or filesystem mutation capability.
pub(crate) struct ReadFiles {
    cas: Cas,
}

impl ReadFiles {
    pub(crate) fn read(&self, book: &Book) -> Result<String> {
        self.cas.read_text(&book.hash, book.bytes)
    }

    pub(crate) fn verify(&self, books: Vec<Book>) -> Vec<Verification> {
        books.into_iter().map(|book| {
            let result = self.read(&book);
            Verification {
                edition_id: book.edition_id,
                valid: result.is_ok(),
                detail: result.err().map_or_else(|| "verified".into(), |e| e.to_string()),
            }
        }).collect()
    }
}

impl Library {
    pub(crate) fn read_files(&self) -> ReadFiles {
        ReadFiles { cas: self.cas.clone() }
    }

    pub(crate) fn lookup_book(&self, id: &str) -> Result<Book> {
        self.db.get(id)
    }

    pub fn read_text(&self, id: &str) -> Result<String> {
        self.read_files().read(&self.lookup_book(id)?)
    }

    pub fn verify(&self) -> Result<Vec<Verification>> {
        Ok(self.read_files().verify(self.list()?))
    }
}
