//! One bounded file executor. No live SQLite access; snapshot validation may
//! open only its own standalone copy. Completion is delivered
//! through the owner's reserved slot, not the public admission queue.
use super::{queue::{Scheduler, Work}, ticket::Reply};
use crate::{BackupReport, Book, DurableJob, Library, Result, Verification, application::{backup::PreparedBackup, imports::{ImportFiles, ImportIntent}, reading::ReadFiles}};
use std::{path::PathBuf, sync::mpsc, thread};

pub(super) struct ImportRequest {
    pub path: PathBuf,
    pub reply: Reply<Book>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IoPhase { Stage, Publish, Cleanup, Read, Verify, BackupCopy }

enum IoJob {
    Stage(ImportRequest),
    StageReserved(DurableJob, PathBuf, Reply<Book>),
    Publish(ImportIntent, Reply<Book>),
    Cleanup(ImportIntent, Book, Reply<Book>),
    Read(Book, Reply<String>),
    Verify(Vec<Book>, Reply<Vec<Verification>>),
    Backup(PreparedBackup, Reply<BackupReport>),
}

pub(super) enum IoDone {
    Staged(Result<ImportIntent>, Reply<Book>),
    Published(ImportIntent, Result<()>, Reply<Book>),
    Cleaned(Book, Reply<Book>),
    Read(Result<String>, Reply<String>),
    Verified(Vec<Verification>, Reply<Vec<Verification>>),
    BackedUp(Result<BackupReport>, Reply<BackupReport>),
}

fn file_loop(files: ImportFiles, reads: ReadFiles, receiver: mpsc::Receiver<IoJob>, scheduler: &Scheduler, mut before: impl FnMut(IoPhase)) {
    while let Ok(job) = receiver.recv() {
        let done = match job {
            IoJob::Stage(request) => {
                before(IoPhase::Stage);
                IoDone::Staged(files.stage(&request.path), request.reply)
            }
            IoJob::StageReserved(job, path, reply) => {
                before(IoPhase::Stage);
                IoDone::Staged(files.stage_reserved(&path,job),reply)
            }
            IoJob::Publish(intent, reply) => {
                before(IoPhase::Publish);
                let result = files.publish(&intent);
                IoDone::Published(intent, result, reply)
            }
            IoJob::Cleanup(intent, book, reply) => {
                before(IoPhase::Cleanup);
                files.cleanup(&intent);
                IoDone::Cleaned(book, reply)
            }
            IoJob::Read(book, reply) => {
                before(IoPhase::Read);
                IoDone::Read(reads.read(&book), reply)
            }
            IoJob::Verify(books, reply) => {
                before(IoPhase::Verify);
                IoDone::Verified(reads.verify(books), reply)
            }
            IoJob::Backup(prepared, reply) => {
                before(IoPhase::BackupCopy);
                IoDone::BackedUp(prepared.finish(), reply)
            }
        };
        scheduler.complete(done);
    }
}

fn dispatch(sender: &mpsc::SyncSender<IoJob>, job: IoJob) {
    // At most one phase is outstanding. Full/disconnected is an invariant
    // failure, not a reason to block the SQLite owner indefinitely.
    assert!(sender.try_send(job).is_ok(), "file executor unavailable");
}

pub(super) fn run(library: &mut Library, scheduler: &Scheduler, before: impl FnMut(IoPhase) + Send) {
    // Scope guarantees the file thread is joined even on owner panic. Library
    // and its root lock outlive the scope. The sender drops before scope joins.
    thread::scope(|scope| {
        let files = library.import_files();
        let reads = library.read_files();
        let (sender, receiver) = mpsc::sync_channel(1);
        scope.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                file_loop(files, reads, receiver, scheduler, before);
            }));
            if result.is_err() { scheduler.io_failed(); }
        });
        let mut active = false;
        while let Some(work) = scheduler.next(active) {
            match work {
                Work::Local(task) => task(library),
                Work::Import(request) => {
                    assert!(!active);
                    request.reply.start();
                    active = true;
                    dispatch(&sender, IoJob::Stage(request));
                }
                Work::ExecuteQueuedImport(id,path,reply) => {
                    assert!(!active);
                    reply.start();
                    match library.prepare_queued_import(&id) {
                        Ok(job) => { active=true; dispatch(&sender,IoJob::StageReserved(job,path,reply)); }
                        Err(error) => reply.finish(Err(error)),
                    }
                }
                Work::RetryImport(id, reply) => {
                    assert!(!active);
                    reply.start();
                    match library.prepare_retry(&id) {
                        Ok(intent) => { active = true; dispatch(&sender, IoJob::Publish(intent, reply)); }
                        Err(error) => reply.finish(Err(error)),
                    }
                }
                Work::Read(id, reply) => {
                    assert!(!active);
                    reply.start();
                    match library.lookup_book(&id) {
                        Ok(book) => { active = true; dispatch(&sender, IoJob::Read(book, reply)); }
                        Err(error) => reply.finish(Err(error)),
                    }
                }
                Work::Verify(reply) => {
                    assert!(!active);
                    reply.start();
                    match library.list() {
                        Ok(books) => { active = true; dispatch(&sender, IoJob::Verify(books, reply)); }
                        Err(error) => reply.finish(Err(error)),
                    }
                }
                Work::Backup(path, reply) => {
                    assert!(!active);
                    reply.start();
                    // Capture on the live SQLite owner. No other bulk work can
                    // run until the file worker finishes copying/verifying.
                    match library.prepare_backup(&path) {
                        Ok(prepared) => { active = true; dispatch(&sender, IoJob::Backup(prepared, reply)); }
                        Err(error) => reply.finish(Err(error)),
                    }
                }
                Work::IoDone(done) => {
                    assert!(active);
                    active = match done {
                        IoDone::Staged(Ok(intent), reply) => match library.record_import(&intent) {
                            Ok(()) => { dispatch(&sender, IoJob::Publish(intent, reply)); true }
                            Err(error) => { reply.finish(Err(error)); false }
                        },
                        IoDone::Staged(Err(error), reply) => { reply.finish(Err(error)); false }
                        IoDone::Published(intent, result, reply) => match library.settle_import(&intent, result) {
                            Ok(book) => { dispatch(&sender, IoJob::Cleanup(intent, book, reply)); true }
                            Err(error) => { reply.finish(Err(error)); false }
                        },
                        IoDone::Cleaned(book, reply) => { reply.finish(Ok(book)); false }
                        IoDone::Read(result, reply) => { reply.finish(result); false }
                        IoDone::Verified(result, reply) => { reply.finish(Ok(result)); false }
                        IoDone::BackedUp(result, reply) => { reply.finish(result); false }
                    };
                }
                Work::IoFailed => panic!("file executor stopped"),
            }
        }
    });
}
