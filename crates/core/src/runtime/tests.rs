use super::{Runtime, RuntimeConfig, JobState, queue::Lane};
use crate::{Error, Library};
use std::{sync::mpsc, time::Duration};
use tempfile::tempdir;

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn reserved_control_capacity_and_priority() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig { control_capacity: 1, bulk_capacity: 1 }).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocker = h.submit(Lane::Bulk, move |_| {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(blocker.state(), JobState::Running);
    let (order_tx, order_rx) = mpsc::channel();
    let bulk_tx = order_tx.clone();
    let bulk = h.submit(Lane::Bulk, move |_| { bulk_tx.send("bulk").unwrap(); Ok(()) }).unwrap();
    assert_eq!(bulk.state(), JobState::Queued);
    assert!(matches!(h.verify(), Err(Error::QueueFull("bulk"))));
    let control = h.submit(Lane::Control, move |_| { order_tx.send("control").unwrap(); Ok(()) }).unwrap();
    assert!(matches!(h.identity(), Err(Error::QueueFull("control"))));
    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    assert_eq!(order_rx.recv_timeout(TIMEOUT).unwrap(), "control");
    assert_eq!(order_rx.recv_timeout(TIMEOUT).unwrap(), "bulk");
    blocker.wait().unwrap();
    control.wait().unwrap();
    bulk.wait().unwrap();
    assert!(matches!(h.list(), Err(Error::RuntimeClosed)));
    assert!(Library::open(dir.path()).is_ok());
}

#[test]
fn bulk_cannot_starve_behind_control_burst() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig { control_capacity: 16, bulk_capacity: 2 }).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocker = h.submit(Lane::Bulk, move |_| {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut tickets = Vec::new();
    for i in 0..12 {
        let tx = tx.clone();
        tickets.push(h.submit(Lane::Control, move |_| { tx.send(i).unwrap(); Ok(()) }).unwrap());
    }
    let bulk = h.submit(Lane::Bulk, move |_| { tx.send(99).unwrap(); Ok(()) }).unwrap();
    release_tx.send(()).unwrap();
    rt.shutdown().unwrap();
    let order: Vec<_> = (0..13).map(|_| rx.recv_timeout(TIMEOUT).unwrap()).collect();
    assert_eq!(order, vec![0,1,2,3,4,5,6,7,99,8,9,10,11]);
    blocker.wait().unwrap();
    bulk.wait().unwrap();
    for ticket in tickets { ticket.wait().unwrap(); }
}

#[test]
fn worker_panic_disconnects_pending_tickets_and_closes_admission() {
    let dir = tempdir().unwrap();
    let rt = Runtime::start(dir.path(), RuntimeConfig::default()).unwrap();
    let h = rt.handle();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = h.submit(Lane::Bulk, move |_| -> crate::Result<()> {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        panic!("test worker failure");
    }).unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let pending = h.identity().unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(rt.shutdown(), Err(Error::WorkerStopped)));
    assert_eq!(pending.state(), JobState::WorkerStopped);
    assert!(matches!(pending.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(running.wait(), Err(Error::WorkerStopped)));
    assert!(matches!(h.identity(), Err(Error::RuntimeClosed)));
    assert!(Library::open(dir.path()).is_ok());
}
