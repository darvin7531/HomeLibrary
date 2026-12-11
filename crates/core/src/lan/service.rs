//! Managed listener and optional periodic synchronization worker.
//! No default listening address or automatic endpoint trust.
use super::{LanClientTls,LanEndpoint,LanPeer,LanServerTls,LanSyncReport,ActiveAsset,AssetSyncReport,BookmarkSyncReport,invalid};
use crate::{Error,Result};
use std::{io::ErrorKind,net::{Shutdown,SocketAddr,TcpListener,TcpStream},
    sync::{Arc,Mutex,MutexGuard,atomic::{AtomicBool,Ordering}},
    thread::{self,JoinHandle},time::Duration};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub struct LanExchangeReport {
    pub received: LanSyncReport,
    pub sent: LanSyncReport,
}

#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct LanListenerStatus {
    pub running: bool,
    pub handled: u64,
    pub failed: u64,
    pub last_error: Option<String>,
}

#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct LanSyncStatus {
    pub running: bool,
    pub syncing: bool,
    pub successful_passes: u64,
    pub failed_passes: u64,
    pub last_report: Option<LanExchangeReport>,
    pub active_asset: Option<ActiveAsset>,
    pub last_asset_report: Option<AssetSyncReport>,
    pub last_bookmark_report: Option<BookmarkSyncReport>,
    pub last_error: Option<String>,
}

fn lock<T>(value:&Mutex<T>)->MutexGuard<'_,T> {
    value.lock().unwrap_or_else(|e|e.into_inner())
}

struct ListenerState {
    stop:AtomicBool,
    active:Mutex<Option<TcpStream>>,
    status:Mutex<LanListenerStatus>,
}
struct ListenerExit(Arc<ListenerState>);
impl Drop for ListenerExit {
    fn drop(&mut self) {
        lock(&self.0.active).take();
        lock(&self.0.status).running=false;
    }
}

/// One bounded sequential listener. The owner explicitly selects the bind
/// address. Stop closes an active accepted socket; no remote shutdown API.
pub struct LanListener {
    address:SocketAddr,
    state:Arc<ListenerState>,
    worker:Option<JoinHandle<()>>,
}
impl LanListener {
    pub fn start(peer:Arc<LanPeer>,tls:LanServerTls,bind:SocketAddr)->Result<Self> {
        let listener=TcpListener::bind(bind)?;
        listener.set_nonblocking(true)?;
        let address=listener.local_addr()?;
        let state=Arc::new(ListenerState{stop:AtomicBool::new(false),active:Mutex::new(None),
            status:Mutex::new(LanListenerStatus{running:true,..Default::default()})});
        let shared=state.clone();
        let worker=thread::Builder::new().name("homelibrary-lan-listener".into()).spawn(move||{
            let _exit=ListenerExit(shared.clone());
            while !shared.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((socket,_))=>{
                        let result=(||->Result<()>{
                            socket.set_nonblocking(false)?;
                            {
                                let mut active=lock(&shared.active);
                                *active=Some(socket.try_clone()?);
                                if shared.stop.load(Ordering::Acquire) {return Err(invalid("LAN listener stopped"));}
                            }
                            peer.serve_connection(&tls,socket)
                        })();
                        lock(&shared.active).take();
                        if shared.stop.load(Ordering::Acquire){break;}
                        let mut status=lock(&shared.status);
                        match result {
                            Ok(())=>{status.handled=status.handled.saturating_add(1);status.last_error=None;}
                            Err(e)=>{status.failed=status.failed.saturating_add(1);status.last_error=Some(e.to_string());}
                        }
                    }
                    Err(e) if e.kind()==ErrorKind::WouldBlock=>thread::park_timeout(Duration::from_millis(50)),
                    Err(e) if e.kind()==ErrorKind::Interrupted=>continue,
                    Err(e)=>{
                        let mut status=lock(&shared.status);
                        status.failed=status.failed.saturating_add(1);
                        status.last_error=Some(e.to_string());
                        break;
                    }
                }
            }
        })?;
        Ok(Self{address,state,worker:Some(worker)})
    }
    pub fn local_addr(&self)->SocketAddr {self.address}
    pub fn status(&self)->LanListenerStatus {lock(&self.state.status).clone()}
    fn request_stop(&self) {
        self.state.stop.store(true,Ordering::Release);
        if let Some(socket)=lock(&self.state.active).as_ref(){let _=socket.shutdown(Shutdown::Both);}
        if let Some(worker)=&self.worker{worker.thread().unpark();}
    }
    pub fn shutdown(mut self)->Result<()> {
        self.request_stop();
        if let Some(worker)=self.worker.take(){worker.join().map_err(|_|Error::WorkerStopped)?;}
        Ok(())
    }
}
impl Drop for LanListener {fn drop(&mut self){self.request_stop();}}

struct SyncState {stop:AtomicBool,status:Mutex<LanSyncStatus>}
struct SyncExit(Arc<SyncState>);
impl Drop for SyncExit {
    fn drop(&mut self){let mut s=lock(&self.0.status);s.running=false;s.syncing=false;s.active_asset=None;}
}

/// Optional single-peer periodic pull+push worker, first pass immediately.
/// No overlapping passes. Stop checked between pages and during interval
/// sleep; a running network/Runtime request may still need to finish.
pub struct LanSyncTask {
    state:Arc<SyncState>,
    worker:Option<JoinHandle<()>>,
}
impl LanSyncTask {
    pub fn start(peer:Arc<LanPeer>,tls:LanClientTls,endpoint:LanEndpoint,interval:Duration)->Result<Self> {
        Self::start_inner(peer,tls,endpoint,interval,false,false,false)
    }
    /// Explicit opt-in; metadata sync alone remains the default.
    pub fn start_with_assets(peer:Arc<LanPeer>,tls:LanClientTls,endpoint:LanEndpoint,interval:Duration)->Result<Self>{
        Self::start_inner(peer,tls,endpoint,interval,true,false,false)
    }
    /// Explicit opt-in; both peers must support typed bookmark exchange.
    pub fn start_with_bookmarks(peer:Arc<LanPeer>,tls:LanClientTls,endpoint:LanEndpoint,interval:Duration,assets:bool)->Result<Self>{
        Self::start_inner(peer,tls,endpoint,interval,assets,true,false)
    }
    /// Optional automatic attachment only after verified asset download.
    pub fn start_with_attachment(peer:Arc<LanPeer>,tls:LanClientTls,endpoint:LanEndpoint,interval:Duration,bookmarks:bool)->Result<Self>{
        Self::start_inner(peer,tls,endpoint,interval,true,bookmarks,true)
    }
    fn start_inner(peer:Arc<LanPeer>,tls:LanClientTls,endpoint:LanEndpoint,interval:Duration,assets:bool,bookmarks:bool,attach:bool)->Result<Self>{
        if interval<Duration::from_secs(5)||interval>Duration::from_secs(86400) {
            return Err(invalid("LAN sync interval must be 5..=86400 seconds"));
        }
        let (_,members)=peer.members()?;
        if endpoint.device==peer.device || !members.iter().any(|e|e.context.device==endpoint.device) {
            return Err(invalid("unknown or self LAN sync target"));
        }
        let state=Arc::new(SyncState{stop:AtomicBool::new(false),
            status:Mutex::new(LanSyncStatus{running:true,..Default::default()})});
        let shared=state.clone();
        let worker=thread::Builder::new().name("homelibrary-lan-sync".into()).spawn(move||{
            let _exit=SyncExit(shared.clone());
            let stopped=||shared.stop.load(Ordering::Acquire);
            while !stopped() {
                lock(&shared.status).syncing=true;
                let result=peer.sync_both_until(&tls,&endpoint,&stopped);
                let result=result.and_then(|report|{
                    lock(&shared.status).last_report=Some(report);
                    if assets{
                        let files=peer.sync_assets_until(&tls,&endpoint,&stopped,&mut |value|lock(&shared.status).active_asset=value,attach)?;
                        let failed=files.failed.len();
                        lock(&shared.status).last_asset_report=Some(files);
                        if failed>0{return Err(invalid("one or more asset downloads failed; see last_asset_report"));}
                    }
                    if bookmarks{
                        let report=peer.sync_bookmarks_until(&tls,&endpoint,&stopped)?;
                        lock(&shared.status).last_bookmark_report=Some(report);
                    }
                    Ok(report)
                });
                {
                    let mut status=lock(&shared.status);
                    status.syncing=false;
                    status.active_asset=None;
                    if stopped(){break;}
                    match result {
                        Ok(report)=>{
                            status.successful_passes=status.successful_passes.saturating_add(1);
                            status.last_report=Some(report);status.last_error=None;
                        }
                        Err(e)=>{
                            status.failed_passes=status.failed_passes.saturating_add(1);
                            status.last_error=Some(e.to_string());
                        }
                    }
                }
                // park_timeout may return spuriously. Keep the requested
                // minimum interval after completion unless stopping.
                let start=std::time::Instant::now();
                while !stopped() {
                    let remaining=interval.saturating_sub(start.elapsed());
                    if remaining.is_zero(){break;}
                    thread::park_timeout(remaining);
                }
            }
        })?;
        Ok(Self{state,worker:Some(worker)})
    }
    pub fn status(&self)->LanSyncStatus {lock(&self.state.status).clone()}
    fn request_stop(&self) {
        self.state.stop.store(true,Ordering::Release);
        if let Some(worker)=&self.worker{worker.thread().unpark();}
    }
    pub fn shutdown(mut self)->Result<()> {
        self.request_stop();
        if let Some(worker)=self.worker.take(){worker.join().map_err(|_|Error::WorkerStopped)?;}
        Ok(())
    }
}
impl Drop for LanSyncTask {fn drop(&mut self){self.request_stop();}}
