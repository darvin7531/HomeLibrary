//! One library owner on a dedicated thread. Volatile bounded command admission;
//! only the command's successful result confirms its durable effects.
mod queue;
mod ticket;
mod commands;
mod enrollment;
mod shared_library;
mod transfer;
mod media;
mod local_media;
mod io;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod backup_tests;

pub use ticket::{JobState, Ticket};
use crate::{DiskPolicy, Error, Library, Result};
use queue::{Lane, Scheduler};
use std::{path::Path, sync::{Arc, mpsc}, thread::{self, JoinHandle}};

#[derive(Debug, Clone, Copy)]
pub struct RuntimeConfig {
    pub control_capacity: usize,
    pub bulk_capacity: usize,
}
impl Default for RuntimeConfig {
    fn default() -> Self {
        Self { control_capacity: 32, bulk_capacity: 8 }
    }
}

pub struct Runtime {
    handle: RuntimeHandle,
    worker: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct RuntimeHandle {
    scheduler: Arc<Scheduler>,
}

// If the worker exits unexpectedly, close admission and drop queued tasks
// (their tickets report WorkerStopped, never a successful/cancelled result).
struct WorkerExit(Arc<Scheduler>);
impl Drop for WorkerExit {
    fn drop(&mut self) { self.0.abort(); }
}

impl Runtime {
    pub fn start(root: impl AsRef<Path>, config: RuntimeConfig) -> Result<Self> {
        Self::start_with_disk_policy(root, config, DiskPolicy::default())
    }

    pub fn start_with_disk_policy(root: impl AsRef<Path>, config: RuntimeConfig, policy: DiskPolicy) -> Result<Self> {
        Self::start_with_hook(root, config, policy, |_| {})
    }

    #[cfg(test)]
    fn start_inner(root: impl AsRef<Path>, config: RuntimeConfig, before: impl FnMut(io::IoPhase) + Send + 'static) -> Result<Self> {
        Self::start_with_hook(root, config, DiskPolicy::default(), before)
    }

    fn start_with_hook(root: impl AsRef<Path>, config: RuntimeConfig, policy: DiskPolicy, before: impl FnMut(io::IoPhase) + Send + 'static) -> Result<Self> {
        if !(1..=1024).contains(&config.control_capacity) || !(1..=1024).contains(&config.bulk_capacity) {
            return Err(Error::Invalid("runtime queue capacities must be in 1..=1024".into()));
        }
        let root = std::path::absolute(root.as_ref())?;
        let scheduler = Arc::new(Scheduler::new(config));
        let worker_scheduler = Arc::clone(&scheduler);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("homelibrary-owner".into()).spawn(move || {
            let _exit = WorkerExit(Arc::clone(&worker_scheduler));
            let mut library = match Library::open_with_disk_policy(root, policy) {
                Ok(library) => library,
                Err(error) => { let _ = ready_tx.send(Err(error)); return; }
            };
            if ready_tx.send(Ok(())).is_err() { return; }
            io::run(&mut library, &worker_scheduler, before);
            // Library (including root lock) is dropped before WorkerExit.
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { handle: RuntimeHandle { scheduler }, worker: Some(worker) }),
            Ok(Err(error)) => { let _ = worker.join(); Err(error) }
            Err(_) => { let _ = worker.join(); Err(Error::WorkerStopped) }
        }
    }

    pub fn handle(&self) -> RuntimeHandle { self.handle.clone() }

    /// Reject new commands, drain admitted tasks, join the worker.
    /// This can block on a currently running filesystem operation.
    pub fn shutdown(mut self) -> Result<()> {
        self.handle.scheduler.close();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| Error::WorkerStopped)?;
        }
        Ok(())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // Nonblocking fallback. The worker drains and releases the root later.
        // Explicit shutdown is required for a confirmed clean exit.
        self.handle.scheduler.close();
    }
}

impl RuntimeHandle {
    fn submit<T, F>(&self, lane: Lane, action: F) -> Result<Ticket<T>>
    where T: Send + 'static, F: FnOnce(&mut Library) -> Result<T> + Send + 'static {
        let (ticket, task) = ticket::task(action);
        self.scheduler.push(lane, task)?;
        Ok(ticket)
    }
}
