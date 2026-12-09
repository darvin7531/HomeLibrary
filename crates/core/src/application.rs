//! Synchronous E0 facade: one owner per data root. No network or UI.
use crate::storage::{RootLock, cas::Cas, sqlite::Db};
use crate::{Book, Checkpoint, Error, Identity, Result, Verification};
use std::path::Path;

pub struct Library {
    db: Db,
    cas: Cas,
    // Drop the database before releasing the process lock.
    _lock: RootLock,
}

impl Library {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let lock = RootLock::acquire(root)?;
        let initialized = root.join(".initialized").try_exists()?;
        let db_path = root.join("library.db");
        if !db_path.try_exists()? {
            let mut retained_data = initialized
                || root.join("library.db-wal").try_exists()?
                || root.join("library.db-shm").try_exists()?;
            for directory in ["objects", "staging"] {
                let path = root.join(directory);
                if path.try_exists()? && std::fs::read_dir(path)?.next().is_some() {
                    retained_data = true;
                }
            }
            if retained_data {
                return Err(Error::Integrity("database missing in an existing data root; restore required".into()));
            }
        }
        let cas = Cas::open(root)?;
        let db = Db::open(&db_path, initialized)?;
        if !initialized {
            let marker = std::fs::OpenOptions::new()
                .write(true).create_new(true).open(root.join(".initialized"))?;
            marker.sync_all()?;
            crate::storage::sync_dir(root)?;
        }
        Ok(Self { db, cas, _lock: lock })
    }

    pub fn identity(&self) -> Result<Identity> {
        self.db.identity()
    }

    pub fn list(&self) -> Result<Vec<Book>> {
        self.db.list()
    }

    pub fn import_txt(&mut self, source: impl AsRef<Path>) -> Result<Book> {
        let source = source.as_ref();
        if !source.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("txt")) {
            return Err(Error::Invalid("E0 imports TXT only".into()));
        }
        let title = source.file_stem().and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| Error::Invalid("missing UTF-8 title".into()))?;
        let staged = self.cas.stage(source)?;
        let job = self.db.begin_import(&staged.hash, staged.bytes)?;
        self.cas.publish(&staged)?;
        self.db.finish_import(&job, title, &staged.hash, staged.bytes)
    }

    pub fn read_text(&self, id: &str) -> Result<String> {
        let book = self.db.get(id)?;
        self.cas.read_text(&book.hash, book.bytes)
    }

    pub fn resume(&self, id: &str) -> Result<Checkpoint> {
        self.db.checkpoint(id)
    }

    pub fn save_checkpoint(&mut self, id: &str, offset: i64, expected_revision: i64) -> Result<Checkpoint> {
        let text = self.read_text(id)?;
        let offset_usize = usize::try_from(offset).map_err(|_| Error::Invalid("negative/overflowing offset".into()))?;
        if !text.is_char_boundary(offset_usize) {
            return Err(Error::Invalid("offset must be a UTF-8 boundary within the book".into()));
        }
        self.db.save(id, offset, expected_revision)
    }

    pub fn verify(&self) -> Result<Vec<Verification>> {
        Ok(self.db.list()?.into_iter().map(|book| {
            let result = self.cas.read_text(&book.hash, book.bytes);
            Verification {
                edition_id: book.edition_id,
                valid: result.is_ok(),
                detail: result.err().map_or_else(|| "verified".into(), |e| e.to_string()),
            }
        }).collect())
    }
}
