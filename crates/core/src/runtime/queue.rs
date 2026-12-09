use super::RuntimeConfig;
use crate::{Error, Library, Result};
use std::{collections::VecDeque, sync::{Condvar, Mutex}};

pub(super) type Task = Box<dyn FnOnce(&mut Library) + Send + 'static>;

#[derive(Clone, Copy)]
pub(super) enum Lane { Control, Bulk }

const CONTROL_BURST: usize = 8;

struct State {
    accepting: bool,
    control: VecDeque<Task>,
    bulk: VecDeque<Task>,
    control_streak: usize,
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
            }),
            ready: Condvar::new(),
        }
    }

    pub(super) fn push(&self, lane: Lane, task: Task) -> Result<()> {
        let mut state = self.state.lock().expect("scheduler mutex");
        if !state.accepting { return Err(Error::RuntimeClosed); }
        let (queue, cap, name) = match lane {
            Lane::Control => (&mut state.control, self.config.control_capacity, "control"),
            Lane::Bulk => (&mut state.bulk, self.config.bulk_capacity, "bulk"),
        };
        if queue.len() >= cap { return Err(Error::QueueFull(name)); }
        queue.push_back(task);
        self.ready.notify_one();
        Ok(())
    }

    pub(super) fn next(&self) -> Option<Task> {
        let mut state = self.state.lock().expect("scheduler mutex");
        loop {
            if !state.control.is_empty() && (state.bulk.is_empty() || state.control_streak < CONTROL_BURST) {
                state.control_streak = (state.control_streak + 1).min(CONTROL_BURST);
                return state.control.pop_front();
            }
            if let Some(task) = state.bulk.pop_front() {
                state.control_streak = 0;
                return Some(task);
            }
            if !state.accepting { return None; }
            state = self.ready.wait(state).expect("scheduler mutex");
        }
    }

    pub(super) fn close(&self) {
        self.state.lock().expect("scheduler mutex").accepting = false;
        self.ready.notify_all();
    }

    pub(super) fn abort(&self) {
        let (control, bulk) = {
            let mut state = self.state.lock().expect("scheduler mutex");
            state.accepting = false;
            (std::mem::take(&mut state.control), std::mem::take(&mut state.bulk))
        };
        // Drop task captures outside the queue lock.
        drop((control, bulk));
        self.ready.notify_all();
    }
}
