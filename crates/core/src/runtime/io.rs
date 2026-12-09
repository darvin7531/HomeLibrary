//! One bounded file executor. No live SQLite access; snapshot validation may
//! open only its own standalone copy. Completion is delivered
//! through the owner's reserved slot, not the public admission queue.
use super::{queue::{Scheduler, Work}, ticket::Reply};
use crate::{BackupReport, Book, DurableJob, Library, Result, Verification, application::{backup::PreparedBackup, catalog_reading::PreparedCatalogRead, imports::{ImportFiles, ImportIntent}, reading::ReadFiles}};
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
    VerifiedTxt(Book, Box<TxtRequest>),
    Verify(Vec<Book>, Reply<Vec<Verification>>),
    Backup(PreparedBackup, Reply<BackupReport>),
}

pub(super) enum IoDone {
    Staged(Result<ImportIntent>, Reply<Book>),
    Published(ImportIntent, Result<()>, Reply<Book>),
    Cleaned(Book, Reply<Book>),
    Read(Result<String>, Reply<String>),
    TxtVerified(Book,Result<String>,Box<TxtRequest>),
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
            IoJob::VerifiedTxt(book,request)=>{
                before(IoPhase::Read);
                let result=reads.read(&book);
                IoDone::TxtVerified(book,result,request)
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
        let mut txt_observation:Option<PreparedCatalogRead>=None;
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
                Work::VerifiedTxt(request)=>{
                    assert!(!active);
                    request.start();
                    assert!(txt_observation.is_none());
                    // Idempotent receipt lookup needs no file phase. New
                    // publication still passes through verified TXT I/O.
                    if let TxtRequest::SharedChoose{command,..}=&*request{
                        match library.shared_choice_receipt(command){
                            Ok(Some(op))=>{
                                let TxtRequest::SharedChoose{reply,..}=*request else{unreachable!()};
                                reply.finish(Ok(op));continue;
                            }
                            Err(error)=>{request.fail(error);continue;}
                            Ok(None)=>{}
                        }
                    }
                    match request.prepare(library){
                        Ok((book,observation))=>{
                            txt_observation=observation;
                            active=true;dispatch(&sender,IoJob::VerifiedTxt(book,request));
                        }
                        Err(error)=>request.fail(error),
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
                        IoDone::TxtVerified(book,result,request)=>{
                            let observation=txt_observation.take();
                            match result{Ok(text)=>request.finish(library,&book,text,observation),Err(error)=>request.fail(error)}
                            false
                        }
                        IoDone::Verified(result, reply) => { reply.finish(Ok(result)); false }
                        IoDone::BackedUp(result, reply) => { reply.finish(result); false }
                    };
                }
                Work::IoFailed => panic!("file executor stopped"),
            }
        }
    });
}

use crate::{history::{Scope,TextSpace,RunKind,Operation,OpId},
    mixed_journal::{TxtCatalogLink,CatalogReadingState,CatalogSharedReadingState,CatalogSharedChoice}};
use uuid::Uuid;

// One bounded file phase shared with ordinary reads. No SQLite capability
// moves to the file worker; the owner revalidates current state on completion.
pub(super) enum TxtRequest{
    Read{scope:Scope,edition:Uuid,reply:Reply<String>},
    Publish{scope:Scope,space:TextSpace,work_request:Uuid,edition_request:Uuid,reply:Reply<TxtCatalogLink>},
    Start{scope:Scope,request:Uuid,space:TextSpace,run:Uuid,kind:RunKind,reply:Reply<Operation>},
    Resume{scope:Scope,edition:Uuid,run_start:OpId,reply:Reply<CatalogReadingState>},
    SharedResume{scope:Scope,edition:Uuid,anchor:OpId,reply:Reply<CatalogSharedReadingState>},
    SharedChoose{command:CatalogSharedChoice,reply:Reply<Operation>},
}
impl TxtRequest{
    fn start(&self){match self{
        Self::Read{reply,..}=>reply.start(),Self::Publish{reply,..}=>reply.start(),
        Self::Start{reply,..}=>reply.start(),Self::Resume{reply,..}=>reply.start(),
        Self::SharedResume{reply,..}=>reply.start(),Self::SharedChoose{reply,..}=>reply.start(),
    }}
    fn fail(self,error:crate::Error){match self{
        Self::Read{reply,..}=>reply.finish(Err(error)),Self::Publish{reply,..}=>reply.finish(Err(error)),
        Self::Start{reply,..}=>reply.finish(Err(error)),Self::Resume{reply,..}=>reply.finish(Err(error)),
        Self::SharedResume{reply,..}=>reply.finish(Err(error)),Self::SharedChoose{reply,..}=>reply.finish(Err(error)),
    }}
    fn prepare(&self,lib:&Library)->Result<(Book,Option<PreparedCatalogRead>)>{
        let prepared=match self{
            Self::Publish{space,..}=>return Ok((lib.prepare_txt_publication(space)?,None)),
            Self::Start{scope,space,..}=>lib.prepare_catalog_start(*scope,space)?,
            Self::Read{scope,edition,..}|Self::SharedResume{scope,edition,..}=>lib.prepare_catalog_read(*scope,*edition,None)?,
            Self::Resume{scope,edition,run_start,..}=>lib.prepare_catalog_read(*scope,*edition,Some(*run_start))?,
            Self::SharedChoose{command,..}=>lib.prepare_catalog_read(command.intent.context.scope,command.edition,None)?,
        };
        Ok((prepared.book.clone(),Some(prepared)))
    }
    fn finish(self,lib:&mut Library,book:&Book,text:String,observation:Option<PreparedCatalogRead>){
        if let Self::Publish{scope,space,work_request,edition_request,reply}=self{
            assert!(observation.is_none());
            reply.finish(lib.finish_txt_publication(scope,&space,work_request,edition_request,book));return;
        }
        let Some(prepared)=observation else{
            self.fail(crate::Error::Integrity("missing catalog read observation".into()));return;
        };
        if &prepared.book!=book{
            self.fail(crate::Error::Integrity("file worker returned wrong book".into()));return;
        }
        match self{
            Self::Read{scope,edition,reply}=>reply.finish(lib.finish_catalog_read(scope,edition,prepared).map(|()|text)),
            Self::Start{scope,request,space,run,kind,reply}=>
                reply.finish(lib.finish_catalog_start(scope,request,&space,run,kind,prepared)),
            Self::Resume{scope,edition,run_start,reply}=>
                reply.finish(lib.finish_catalog_state(scope,edition,run_start,prepared,&text)),
            Self::SharedResume{scope,edition,anchor,reply}=>
                reply.finish(lib.finish_catalog_shared_state(scope,edition,anchor,prepared,&text)),
            Self::SharedChoose{command,reply}=>reply.finish(lib.finish_shared_choice(&command,prepared,&text)),
            Self::Publish{..}=>unreachable!("publication handled"),
        }
    }
}
