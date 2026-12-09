use super::queue::Task;
use crate::{Error, Library, Result};
use std::sync::{Arc, atomic::{AtomicU8, Ordering}, mpsc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum JobState {
    Queued = 0,
    Running = 1,
    Finished = 2,
    WorkerStopped = 3,
}

pub struct Ticket<T> {
    state: Arc<AtomicU8>,
    receiver: mpsc::Receiver<Result<T>>,
}

impl<T> Ticket<T> {
    pub fn state(&self) -> JobState {
        match self.state.load(Ordering::Acquire) {
            0 => JobState::Queued,
            1 => JobState::Running,
            2 => JobState::Finished,
            _ => JobState::WorkerStopped,
        }
    }

    /// Consumes the ticket and waits for a typed result.
    pub fn wait(self) -> Result<T> {
        self.receiver.recv().unwrap_or(Err(Error::WorkerStopped))
    }

    /// Nonblocking result retrieval. Returns the ticket back if not ready.
    pub fn try_take(self) -> std::result::Result<Result<T>, Self> {
        match self.receiver.try_recv() {
            Ok(result) => Ok(result),
            Err(mpsc::TryRecvError::Empty) => Err(self),
            Err(mpsc::TryRecvError::Disconnected) => Ok(Err(Error::WorkerStopped)),
        }
    }
}

struct Completion(Arc<AtomicU8>);
impl Drop for Completion {
    fn drop(&mut self) {
        if self.0.load(Ordering::Acquire) != JobState::Finished as u8 {
            self.0.store(JobState::WorkerStopped as u8, Ordering::Release);
        }
    }
}

pub(super) struct Reply<T> {
    completion: Completion,
    sender: mpsc::SyncSender<Result<T>>,
}

impl<T> Reply<T> {
    pub(super) fn start(&self) {
        self.completion.0.store(JobState::Running as u8, Ordering::Release);
    }

    pub(super) fn finish(self, result: Result<T>) {
        self.completion.0.store(JobState::Finished as u8, Ordering::Release);
        let _ = self.sender.send(result);
    }
}

pub(super) fn pair<T>() -> (Ticket<T>, Reply<T>) {
    let state = Arc::new(AtomicU8::new(JobState::Queued as u8));
    let completion = Completion(Arc::clone(&state));
    let (sender, receiver) = mpsc::sync_channel(1);
    (Ticket { state, receiver }, Reply { completion, sender })
}

pub(super) fn task<T, F>(action: F) -> (Ticket<T>, Task)
where T: Send + 'static, F: FnOnce(&mut Library) -> Result<T> + Send + 'static {
    let (ticket, reply) = pair();
    let task: Task = Box::new(move |library| {
        reply.start();
        reply.finish(action(library));
    });
    (ticket, task)
}
