use super::Library;
use crate::{Book, DurableJob, DurableJobPage, DurableJobState, Error, Result};
use std::path::Path;
use uuid::Uuid;

fn check_id(id: &str) -> Result<()> {
    if !Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string()==id) {
        return Err(Error::Invalid("durable job requires a canonical UUID".into()));
    }
    Ok(())
}

impl Library {
    /// Successful return confirms the request is durable, not the source bytes.
    pub fn enqueue_import(&self, id: &str, title: &str) -> Result<DurableJob> {
        check_id(id)?;
        if title.trim().is_empty() || title.len()>1024 || title.contains('\0') {
            return Err(Error::Invalid("job title must be nonempty and at most 1024 UTF-8 bytes".into()));
        }
        self.db.enqueue_import(id,title)
    }

    pub fn durable_job(&self, id: &str) -> Result<DurableJob> {
        check_id(id)?;
        self.db.durable_job(id)
    }

    pub fn durable_jobs(&self, after: &str, limit: usize) -> Result<DurableJobPage> {
        if !after.is_empty() { check_id(after)?; }
        if !(1..=64).contains(&limit) {
            return Err(Error::Invalid("job page limit must be 1..=64".into()));
        }
        self.db.durable_jobs(after,limit)
    }

    pub(crate) fn prepare_queued_import(&self,id:&str) -> Result<DurableJob> {
        let job = self.durable_job(id)?;
        if job.state != DurableJobState::AwaitingSource {
            return Err(Error::Invalid("job already bound, completed or cancelled; inspect status or retry existing intent".into()));
        }
        Ok(job)
    }

    pub fn execute_queued_import(&mut self, id:&str, source:impl AsRef<Path>) -> Result<Book> {
        let job = self.prepare_queued_import(id)?;
        let intent = self.import_files().stage_reserved(source.as_ref(),job)?;
        self.record_import(&intent)?;
        self.complete_import(&intent)
    }

    pub fn cancel_queued_import(&self,id:&str) -> Result<DurableJob> {
        check_id(id)?;
        self.db.cancel_queued_import(id)
    }
}
