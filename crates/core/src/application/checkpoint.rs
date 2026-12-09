use super::Library;
use super::ports::{CheckpointRepository, VerifiedTextSource};
use crate::{Book, Checkpoint, Error, Result};

pub(super) struct CheckpointCache<S> {
    entry: Option<Entry<S>>,
}

impl<S> Default for CheckpointCache<S> {
    fn default() -> Self { Self { entry: None } }
}

struct Entry<S> {
    hash: String,
    stamp: S,
    text: String,
}

impl<S: Eq> CheckpointCache<S> {
    pub(super) fn validate(&mut self, source: &impl VerifiedTextSource<Stamp=S>, book: &Book, offset: i64) -> Result<()> {
        // Only one verified book is retained. The next call must check the
        // actual file identity, size and timestamps even on a cache hit.
        let previous = self.entry.take();
        let stamp = source.stamp(book)?;
        let entry = match previous {
            Some(entry) if entry.hash == book.hash && entry.stamp == stamp => entry,
            _ => {
                let mut text = source.read_verified(book)?;
                if source.stamp(book)? != stamp {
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

    fn save(&mut self, repository: &mut impl CheckpointRepository,
        source: &impl VerifiedTextSource<Stamp=S>, id: &str, offset: i64,
        expected_revision: i64) -> Result<Checkpoint> {
        let book = repository.lookup(id)?;
        self.validate(source, &book, offset)?;
        repository.commit(id, offset, expected_revision)
    }
}

impl Library {
    pub fn resume(&self, id: &str) -> Result<Checkpoint> {
        CheckpointRepository::load(&self.db, id)
    }

    pub fn save_checkpoint(&mut self, id: &str, offset: i64, expected_revision: i64) -> Result<Checkpoint> {
        self.checkpoint_cache.save(&mut self.db, &self.cas, id, offset, expected_revision)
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

#[cfg(test)]
mod port_tests {
    use super::*;
    use std::cell::Cell;

    struct MemoryRepo {
        book: Book,
        value: Checkpoint,
        reject: bool,
        commits: usize,
    }
    impl CheckpointRepository for MemoryRepo {
        fn lookup(&self, id:&str) -> Result<Book> {
            if id != self.book.edition_id { return Err(Error::NotFound(id.into())); }
            Ok(self.book.clone())
        }
        fn load(&self, _: &str) -> Result<Checkpoint> { Ok(self.value.clone()) }
        fn commit(&mut self, _: &str, offset:i64, expected_revision:i64) -> Result<Checkpoint> {
            self.commits+=1;
            if self.reject { return Err(Error::Io(std::io::Error::other("injected write failure"))); }
            if self.value.revision!=expected_revision {
                return Err(Error::Conflict { expected:expected_revision, actual:self.value.revision });
            }
            self.value=Checkpoint { byte_offset:offset, revision:expected_revision+1 };
            Ok(self.value.clone())
        }
    }

    struct TextSource { stamp: Cell<u64>, reads: Cell<usize>, damaged: Cell<bool> }
    impl VerifiedTextSource for TextSource {
        type Stamp=u64;
        fn stamp(&self,_:&Book)->Result<u64>{Ok(self.stamp.get())}
        fn read_verified(&self,_:&Book)->Result<String>{
            self.reads.set(self.reads.get()+1);
            if self.damaged.get(){return Err(Error::Integrity("injected invalid object".into()));}
            Ok("aмир".into())
        }
    }

    #[test]
    fn use_case_without_sqlite_or_filesystem_rejects_bad_offset_and_failed_commit() {
        let mut repo=MemoryRepo {
            book:Book { edition_id:"book".into(),title:"test".into(),hash:"fixture".into(),bytes:7 },
            value:Checkpoint { byte_offset:0,revision:0 },
            reject:false, commits:0,
        };
        let source=TextSource { stamp:Cell::new(1),reads:Cell::new(0),damaged:Cell::new(false) };
        let mut cache=CheckpointCache::default();
        assert!(cache.save(&mut repo,&source,"book",2,0).is_err());
        assert_eq!(repo.commits,0);
        let saved=cache.save(&mut repo,&source,"book",3,0).unwrap();
        assert_eq!(source.reads.get(),1);
        repo.reject=true;
        assert!(cache.save(&mut repo,&source,"book",5,1).is_err());
        assert_eq!(repo.load("book").unwrap(),saved);
        repo.reject=false;
        source.stamp.set(2);
        source.damaged.set(true);
        assert!(cache.save(&mut repo,&source,"book",5,1).is_err());
        assert!(cache.entry.is_none());
        assert_eq!(repo.load("book").unwrap(),saved);
        assert_eq!(repo.commits,2);
        source.damaged.set(false);
        assert_eq!(cache.save(&mut repo,&source,"book",5,1).unwrap().revision,2);
        assert_eq!(source.reads.get(),3);
        assert!(matches!(cache.save(&mut repo,&source,"book",7,1),Err(Error::Conflict { .. })));
        assert_eq!(repo.load("book").unwrap().byte_offset,5);
    }
}
