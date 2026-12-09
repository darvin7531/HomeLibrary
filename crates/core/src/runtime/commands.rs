use super::{RuntimeHandle, Ticket, queue::{Lane, Work}};
use crate::{BackupReport, Book, Checkpoint, Identity, ImportStatus, RecoveryPage, RecoveryReport, Result, Verification};
use std::path::Path;

impl RuntimeHandle {
    pub fn identity(&self) -> Result<Ticket<Identity>> {
        self.submit(Lane::Control, |lib| lib.identity())
    }
    pub fn list(&self) -> Result<Ticket<Vec<Book>>> {
        self.submit(Lane::Control, |lib| lib.list())
    }
    pub fn resume(&self, id: impl Into<String>) -> Result<Ticket<Checkpoint>> {
        let id = id.into();
        self.submit(Lane::Control, move |lib| lib.resume(&id))
    }
    pub fn save_checkpoint(&self, id: impl Into<String>, offset: i64, expected_revision: i64) -> Result<Ticket<Checkpoint>> {
        let id = id.into();
        self.submit(Lane::Control, move |lib| lib.save_checkpoint(&id, offset, expected_revision))
    }
    pub fn import_status(&self) -> Result<Ticket<Vec<ImportStatus>>> {
        self.submit(Lane::Control, |lib| lib.import_status())
    }
    pub fn recovery_page(&self, after: i64, limit: usize) -> Result<Ticket<RecoveryPage>> {
        self.submit(Lane::Control, move |lib| lib.recovery_page(after, limit))
    }
    pub fn startup_recovery(&self) -> Result<Ticket<RecoveryReport>> {
        self.submit(Lane::Control, |lib| Ok(lib.startup_recovery()))
    }
    pub fn retry_import(&self, id: impl Into<String>) -> Result<Ticket<Book>> {
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::RetryImport(id.into(), reply))?;
        Ok(ticket)
    }
    pub fn import_txt(&self, path: impl AsRef<Path>) -> Result<Ticket<Book>> {
        let path = std::path::absolute(path.as_ref())?;
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_import(super::io::ImportRequest { path, reply })?;
        Ok(ticket)
    }
    pub fn read_text(&self, id: impl Into<String>) -> Result<Ticket<String>> {
        let id = id.into();
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Read(id, reply))?;
        Ok(ticket)
    }
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<Ticket<BackupReport>> {
        let path = std::path::absolute(destination.as_ref())?;
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Backup(path, reply))?;
        Ok(ticket)
    }
    pub fn verify(&self) -> Result<Ticket<Vec<Verification>>> {
        let (ticket, reply) = super::ticket::pair();
        self.scheduler.push_work(Lane::Bulk, Work::Verify(reply))?;
        Ok(ticket)
    }
}
