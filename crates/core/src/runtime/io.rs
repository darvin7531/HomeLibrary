//! One bounded import executor. No SQL access. Completion is delivered
//! through the owner's reserved slot, not the public admission queue.
use super::{queue::{Scheduler, Work}, ticket::Reply};
use crate::{Book, Library, Result, application::imports::{ImportFiles, ImportIntent}};
use std::{path::PathBuf, sync::mpsc, thread};

pub(super) struct ImportRequest {
    pub path: PathBuf,
    pub reply: Reply<Book>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IoPhase { Stage, Publish, Cleanup }

enum IoJob {
    Stage(ImportRequest),
    Publish(ImportIntent, Reply<Book>),
    Cleanup(ImportIntent, Book, Reply<Book>),
}

pub(super) enum IoDone {
    Staged(Result<ImportIntent>, Reply<Book>),
    Published(ImportIntent, Result<()>, Reply<Book>),
    Cleaned(Book, Reply<Book>),
}

fn file_loop(files: ImportFiles, receiver: mpsc::Receiver<IoJob>, scheduler: &Scheduler, mut before: impl FnMut(IoPhase)) {
    while let Ok(job) = receiver.recv() {
        let done = match job {
            IoJob::Stage(request) => {
                before(IoPhase::Stage);
                IoDone::Staged(files.stage(&request.path), request.reply)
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
        };
        scheduler.complete(done);
    }
}

fn dispatch(sender: &mpsc::SyncSender<IoJob>, job: IoJob) {
    // At most one phase is outstanding. Full/disconnected is an invariant
    // failure, not a reason to block the SQLite owner indefinitely.
    assert!(sender.try_send(job).is_ok(), "import executor unavailable");
}

pub(super) fn run(library: &mut Library, scheduler: &Scheduler, before: impl FnMut(IoPhase) + Send) {
    // Scope guarantees the file thread is joined even on owner panic. Library
    // and its root lock outlive the scope. The sender drops before scope joins.
    thread::scope(|scope| {
        let files = library.import_files();
        let (sender, receiver) = mpsc::sync_channel(1);
        scope.spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                file_loop(files, receiver, scheduler, before);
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
                    };
                }
                Work::IoFailed => panic!("import file executor stopped"),
            }
        }
    });
}
