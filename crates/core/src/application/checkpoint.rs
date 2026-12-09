use super::Library;
use crate::{Book, Checkpoint, Error, Result, storage::cas::{Cas, FileStamp}};

#[derive(Default)]
pub(super) struct CheckpointCache {
    entry: Option<Entry>,
}

struct Entry {
    hash: String,
    stamp: FileStamp,
    text: String,
}

impl CheckpointCache {
    fn validate(&mut self, cas: &Cas, book: &Book, offset: i64) -> Result<()> {
        // Only one verified book is retained. The next call must check the
        // actual file identity, size and timestamps even on a cache hit.
        let previous = self.entry.take();
        let stamp = cas.stamp(&book.hash, book.bytes)?;
        let entry = match previous {
            Some(entry) if entry.hash == book.hash && entry.stamp == stamp => entry,
            _ => {
                let mut text = cas.read_text(&book.hash, book.bytes)?;
                if cas.stamp(&book.hash, book.bytes)? != stamp {
                    return Err(Error::Integrity("object changed during checkpoint validation".into()));
                }
                text.shrink_to_fit();
                Entry { hash: book.hash.clone(), stamp, text }
            }
        };
        let valid = usize::try_from(offset).ok().is_some_and(|offset| entry.text.is_char_boundary(offset));
        self.entry = Some(entry);
        if !valid {
            return Err(Error::Invalid("offset must be a UTF-8 boundary within the book".into()));
        }
        Ok(())
    }
}

impl Library {
    pub fn resume(&self, id: &str) -> Result<Checkpoint> {
        self.db.checkpoint(id)
    }

    pub fn save_checkpoint(&mut self, id: &str, offset: i64, expected_revision: i64) -> Result<Checkpoint> {
        let book = self.db.get(id)?;
        self.checkpoint_cache.validate(&self.cas, &book, offset)?;
        self.db.save(id, offset, expected_revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn cache_is_single_entry_and_revalidates_replaced_file() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("live");
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, "Hello, мир!").unwrap();
        fs::write(&second, "Other").unwrap();
        let mut lib = Library::open(&root).unwrap();
        let a = lib.import_txt(first).unwrap();
        let b = lib.import_txt(second).unwrap();
        lib.save_checkpoint(&a.edition_id, 7, 0).unwrap();
        let cached = lib.checkpoint_cache.entry.as_ref().unwrap();
        assert_eq!(cached.hash, a.hash);
        let stamp = cached.stamp.clone();
        let ptr = cached.text.as_ptr();
        lib.save_checkpoint(&a.edition_id, 9, 1).unwrap();
        let cached = lib.checkpoint_cache.entry.as_ref().unwrap();
        assert_eq!(cached.stamp, stamp);
        assert_eq!(cached.text.as_ptr(), ptr);
        assert!(lib.save_checkpoint(&a.edition_id, 8, 2).is_err());
        lib.save_checkpoint(&b.edition_id, 5, 0).unwrap();
        assert_eq!(lib.checkpoint_cache.entry.as_ref().unwrap().hash, b.hash);
        lib.save_checkpoint(&a.edition_id, 7, 2).unwrap();

        // Same-length replacement is not a cache hit, even if the UTF-8
        // boundaries happen to be identical. Hold old inode alive.
        let path = root.join("objects").join(&a.hash);
        let old = fs::File::open(&path).unwrap();
        let replacement = root.join("replacement");
        fs::write(&replacement, "Hallo, мир!").unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(matches!(lib.save_checkpoint(&a.edition_id, 9, 3), Err(Error::Integrity(_))));
        assert!(lib.checkpoint_cache.entry.is_none());
        assert_eq!(lib.resume(&a.edition_id).unwrap().revision, 3);
        drop(old);
    }

    #[test]
    fn missing_cached_object_rejects_checkpoint_and_retains_previous() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("live");
        let source = dir.path().join("book.txt");
        fs::write(&source, "hello").unwrap();
        let mut lib = Library::open(&root).unwrap();
        let book = lib.import_txt(source).unwrap();
        lib.save_checkpoint(&book.edition_id, 2, 0).unwrap();
        fs::remove_file(root.join("objects").join(&book.hash)).unwrap();
        assert!(lib.save_checkpoint(&book.edition_id, 3, 1).is_err());
        assert!(lib.checkpoint_cache.entry.is_none());
        assert_eq!(lib.resume(&book.edition_id).unwrap().byte_offset, 2);
    }
}
