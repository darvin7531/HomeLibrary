#![forbid(unsafe_code)]

mod application;
mod domain;
mod error;
mod storage;
mod runtime;

pub use application::{Library,LocalHistoryPage,LocalHistoryRun};
pub use domain::{BackupReport, Book, BookCursor, BookPage, MAX_BOOK_PAGE, Checkpoint, DurableJob, DurableJobPage, DurableJobState, Identity, ImportStatus, RecoveryPage, RecoveryReport, STARTUP_RECOVERY_LIMIT, Verification};
pub use error::{Error, Result};
pub use storage::budget::DiskPolicy;

pub use runtime::{Runtime, RuntimeConfig, RuntimeHandle, Ticket, JobState};

/// Experimental E1 offline domain model. No persistent or network admission yet.
pub use domain::history;

/// Experimental E1 catalog projection from complete, effective typed facts.
pub use domain::catalog;

/// Experimental common stream replay for catalog and reading history.
pub use domain::mixed_journal;

/// E2 offline trust-contract spike, never an authenticated membership grant.
pub use domain::replication;

/// Explicitly provisioned direct LAN replication transport.
pub mod lan;

/// Bounded shared file transfer contracts.
pub mod transfer;

/// Signed binary asset manifests and transfer progress.
pub mod media;

pub mod local_media;
pub mod activity;
pub mod archive;
pub mod archive_zip;

/// Explicitly reviewed offline two-device bootstrap.
pub mod pairing;

pub use application::TxtBookmark;

pub mod media_bookmark;

pub use application::SharedMetadata;

pub use application::{ProgressIntent,AutoProgressResult};

pub mod backup_bundle;
