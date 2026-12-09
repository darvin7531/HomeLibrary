use super::{RuntimeConfig, io::{ImportRequest, IoDone}, ticket::Reply};
use crate::{BackupReport, Error, Library, Result, Verification};
use std::path::PathBuf;
use std::{collections::VecDeque, sync::{Condvar, Mutex}};

pub(super) type Task = Box<dyn FnOnce(&mut Library) + Send + 'static>;

#[derive(Clone, Copy)]
pub(super) enum Lane { Control, Bulk }

pub(super) enum Work {
    Local(Task),
    Import(ImportRequest),
    RetryImport(String, Reply<crate::Book>),
    ExecuteQueuedImport(String, PathBuf, Reply<crate::Book>),
    Read(String, Reply<String>),
    VerifiedTxt(Box<super::io::TxtRequest>),
    Verify(Reply<Vec<Verification>>),
    Backup(PathBuf, Reply<BackupReport>),
    IoDone(IoDone),
    IoFailed,
}

const CONTROL_BURST: usize = 8;

struct State {
    accepting: bool,
    control: VecDeque<Work>,
    bulk: VecDeque<Work>,
    control_streak: usize,
    completion: Option<IoDone>,
    io_failed: bool,
}

pub(super) struct Scheduler {
    config: RuntimeConfig,
    state: Mutex<State>,
    ready: Condvar,
}

impl Scheduler {
    pub(super) fn new(config: RuntimeConfig) -> Self {
        Self {
            config,
            state: Mutex::new(State {
                accepting: true, control: VecDeque::new(), bulk: VecDeque::new(), control_streak: 0,
                completion: None, io_failed: false,
            }),
            ready: Condvar::new(),
        }
    }

    pub(super) fn push(&self, lane: Lane, task: Task) -> Result<()> {
        self.push_work(lane, Work::Local(task))
    }

    pub(super) fn push_import(&self, request: ImportRequest) -> Result<()> {
        self.push_work(Lane::Bulk, Work::Import(request))
    }

    pub(super) fn push_work(&self, lane: Lane, work: Work) -> Result<()> {
        let mut state = self.state.lock().expect("scheduler mutex");
        if !state.accepting { return Err(Error::RuntimeClosed); }
        let (queue, cap, name) = match lane {
            Lane::Control => (&mut state.control, self.config.control_capacity, "control"),
            Lane::Bulk => (&mut state.bulk, self.config.bulk_capacity, "bulk"),
        };
        if queue.len() >= cap { return Err(Error::QueueFull(name)); }
        queue.push_back(work);
        self.ready.notify_one();
        Ok(())
    }

    // Only one file phase can be in flight. Its completion has a reserved
    // slot independent of user capacity and remains accepted during shutdown.
    pub(super) fn complete(&self, done: IoDone) {
        let mut state = self.state.lock().expect("scheduler mutex");
        assert!(state.completion.is_none(), "multiple file completions");
        state.completion = Some(done);
        self.ready.notify_one();
    }

    pub(super) fn io_failed(&self) {
        let mut state = self.state.lock().expect("scheduler mutex");
        state.accepting = false;
        state.io_failed = true;
        self.ready.notify_all();
    }

    pub(super) fn next(&self, file_active: bool) -> Option<Work> {
        let mut state = self.state.lock().expect("scheduler mutex");
        loop {
            if state.io_failed { return Some(Work::IoFailed); }
            if let Some(done) = state.completion.take() { return Some(Work::IoDone(done)); }
            if !state.control.is_empty() && (file_active || state.bulk.is_empty() || state.control_streak < CONTROL_BURST) {
                state.control_streak = (state.control_streak + 1).min(CONTROL_BURST);
                return state.control.pop_front();
            }
            if !file_active {
                if let Some(task) = state.bulk.pop_front() {
                    state.control_streak = 0;
                    return Some(task);
                }
                if !state.accepting { return None; }
            }
            // Even when closed, wait for the active file task's internal completion.
            state = self.ready.wait(state).expect("scheduler mutex");
        }
    }

    pub(super) fn close(&self) {
        self.state.lock().expect("scheduler mutex").accepting = false;
        self.ready.notify_all();
    }

    pub(super) fn abort(&self) {
        let (control, bulk, completion) = {
            let mut state = self.state.lock().expect("scheduler mutex");
            state.accepting = false;
            (std::mem::take(&mut state.control), std::mem::take(&mut state.bulk), state.completion.take())
        };
        drop((control, bulk, completion));
        self.ready.notify_all();
    }
}
