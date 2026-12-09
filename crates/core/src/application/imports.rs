use super::Library;
use crate::{Book, DurableJob, Error, ImportStatus, RecoveryPage, RecoveryReport, Result, storage::cas::Cas};
pub(crate) use crate::storage::sqlite::ImportIntent;
use std::path::Path;
use uuid::Uuid;

// The file executor receives only this narrow capability, never SQLite or
// the root lock. Its lifetime is bounded by the owner runtime.
pub(crate) struct ImportFiles {
    cas: Cas,
}

impl ImportFiles {
    pub(crate) fn stage(&self, source: &Path) -> Result<ImportIntent> {
        let title = text_title(source)?;
        self.stage_named(source, title)
    }

    pub(crate) fn stage_reserved(&self, source: &Path, job: DurableJob) -> Result<ImportIntent> {
        text_title(source)?;
        let mut intent = self.stage_named(source, &job.title)?;
        intent.id = job.id;
        Ok(intent)
    }

    fn stage_named(&self, source: &Path, title: &str) -> Result<ImportIntent> {
        let staged = self.cas.stage(source)?;
        Ok(ImportIntent {
            id: Uuid::new_v4().to_string(),
            hash: staged.hash, bytes: staged.bytes,
            title: Some(title.into()), stage_id: Some(staged.id),
        })
    }

    pub(crate) fn publish(&self, intent: &ImportIntent) -> Result<()> {
        let stage = intent.stage_id.as_deref().ok_or_else(|| Error::Integrity("legacy import missing recovery data".into()))?;
        self.cas.publish(stage, &intent.hash, intent.bytes)
    }

    pub(crate) fn cleanup(&self, intent: &ImportIntent) {
        if let Some(stage) = &intent.stage_id {
            // Commit already succeeded; a failed cleanup leaves retained bytes.
            let _ = self.cas.cleanup_stage(stage, &intent.hash, intent.bytes);
        }
    }
}

fn text_title(source: &Path) -> Result<&str> {
    if !source.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("txt")) {
        return Err(Error::Invalid("E0 imports TXT only".into()));
    }
    source.file_stem().and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::Invalid("missing UTF-8 title".into()))
}

impl Library {
    pub(crate) fn import_files(&self) -> ImportFiles {
        ImportFiles { cas: self.cas.clone() }
    }

    pub fn import_txt(&mut self, source: impl AsRef<Path>) -> Result<Book> {
        let source = source.as_ref();
        let intent = self.prepare_import(source, text_title(source)?)?;
        self.complete_import(&intent)
    }

    fn prepare_import(&mut self, source: &Path, title: &str) -> Result<ImportIntent> {
        let intent = self.import_files().stage_named(source, title)?;
        self.record_import(&intent)?;
        Ok(intent)
    }

    pub(crate) fn record_import(&self, intent: &ImportIntent) -> Result<()> {
        // Keep staged bytes even if a database commit fails ambiguously.
        self.db.begin_import(intent)
    }

    pub(crate) fn settle_import(&mut self, intent: &ImportIntent, published: Result<()>) -> Result<Book> {
        match published.and_then(|()| self.db.finish_import(intent)) {
            Ok(book) => Ok(book),
            Err(error) => {
                self.db.interrupt_import(&intent.id, &error.to_string())?;
                Err(error)
            }
        }
    }

    pub(super) fn complete_import(&mut self, intent: &ImportIntent) -> Result<Book> {
        let files = self.import_files();
        let book = self.settle_import(intent, files.publish(intent))?;
        files.cleanup(intent);
        Ok(book)
    }

    pub fn recovery_page(&self, after: i64, limit: usize) -> Result<RecoveryPage> {
        self.db.recovery_page(after, limit)
    }

    pub fn startup_recovery(&self) -> RecoveryReport {
        self.startup_recovery.clone()
    }

    pub(crate) fn prepare_retry(&self, id: &str) -> Result<ImportIntent> {
        let intent = self.db.unfinished_import(id)?;
        if intent.title.is_none() || intent.stage_id.is_none() {
            self.db.interrupt_import(id, "legacy intent: reimport source to retry")?;
            return Err(Error::Invalid("legacy intent: reimport source to retry".into()));
        }
        Ok(intent)
    }

    /// Retry an existing durable intent, never create a second job.
    pub fn retry_import(&mut self, id: &str) -> Result<Book> {
        let intent = self.prepare_retry(id)?;
        self.complete_import(&intent)
    }

    pub(super) fn recover_imports(&mut self) -> Result<()> {
        let page = self.db.startup_recovery_page(crate::STARTUP_RECOVERY_LIMIT)?;
        let mut report = RecoveryReport { attempted: page.job_ids.len(), next_after: page.next_after, ..RecoveryReport::default() };
        for id in page.job_ids {
            self.db.advance_recovery_cursor(&id)?;
            match self.retry_import(&id) {
                Ok(_) => report.completed += 1,
                Err(e @ Error::Sqlite(_)) => return Err(e),
                Err(_) => report.interrupted += 1,
            }
        }
        self.startup_recovery = report;
        Ok(())
    }

    pub fn import_status(&self) -> Result<Vec<ImportStatus>> {
        self.db.import_status()
    }
}

#[cfg(test)]
mod crash_tests;
