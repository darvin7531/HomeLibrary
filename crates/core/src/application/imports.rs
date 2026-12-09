use super::Library;
use crate::{Book, Error, ImportStatus, Result, storage::sqlite::ImportIntent};
use std::path::Path;
use uuid::Uuid;

impl Library {
    pub fn import_txt(&mut self, source: impl AsRef<Path>) -> Result<Book> {
        let source = source.as_ref();
        if !source.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("txt")) {
            return Err(Error::Invalid("E0 imports TXT only".into()));
        }
        let title = source.file_stem().and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| Error::Invalid("missing UTF-8 title".into()))?;
        let intent = self.prepare_import(source, title)?;
        self.complete_import(&intent)
    }

    fn prepare_import(&mut self, source: &Path, title: &str) -> Result<ImportIntent> {
        let staged = self.cas.stage(source)?;
        let intent = ImportIntent {
            id: Uuid::new_v4().to_string(),
            hash: staged.hash, bytes: staged.bytes,
            title: Some(title.into()), stage_id: Some(staged.id),
        };
        // Keep staged bytes even if a database commit fails ambiguously.
        self.db.begin_import(&intent)?;
        Ok(intent)
    }

    fn complete_import(&mut self, intent: &ImportIntent) -> Result<Book> {
        let stage = intent.stage_id.as_deref().ok_or_else(|| Error::Integrity("legacy import missing recovery data".into()))?;
        let result = self.cas.publish(stage, &intent.hash, intent.bytes)
            .and_then(|()| self.db.finish_import(intent));
        match result {
            Ok(book) => {
                // Commit succeeded. Cleanup failure cannot turn it into a failed import.
                let _ = self.cas.cleanup_stage(stage, &intent.hash, intent.bytes);
                Ok(book)
            }
            Err(e) => {
                self.db.interrupt_import(&intent.id, &e.to_string())?;
                Err(e)
            }
        }
    }

    pub(super) fn recover_imports(&mut self) -> Result<()> {
        for intent in self.db.unfinished_imports()? {
            if intent.title.is_none() || intent.stage_id.is_none() {
                self.db.interrupt_import(&intent.id, "legacy intent: reimport source to retry")?;
                continue;
            }
            if let Err(e @ Error::Sqlite(_)) = self.complete_import(&intent) {
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn import_status(&self) -> Result<Vec<ImportStatus>> {
        self.db.import_status()
    }
}

#[cfg(test)]
mod crash_tests;
