//! First direct LAN replication transport. TLS 1.3 protects confidentiality;
//! role-bound Ed25519 proofs over a TLS exporter authenticate enrolled devices.
//! Explicitly provisioned server CA/certificate; no discovery, pairing UI,
//! certificate generation, epoch cutover, or production admission yet.
use crate::{Error, Result, RuntimeHandle, history::{JournalReceipt, MAX_INTEGER,
    MAX_JOURNAL_BATCH, MAX_JOURNAL_RECORDS}, mixed_journal::{decode_mixed,
    MAX_MIXED_BATCH_BYTES, MAX_MIXED_RECORD_BYTES}, replication::{DeviceId,
    EnrollmentAnchor, EnrollmentEvidence, SignedOperation}};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig,
    ServerConnection, StreamOwned, pki_types::{CertificateDer, PrivateKeyDer, ServerName}};
use std::{io::{Read, Write}, net::{SocketAddr, TcpStream}, sync::Arc, time::Duration};
use uuid::Uuid;

const ALPN: &[u8] = b"homelibrary-sync/1";
const EXPORTER: &[u8] = b"EXPORTER-HomeLibrary-sync-v1";
const AUTH_DOMAIN: &[u8] = b"HomeLibrary/sync-session/v1\0";
const FRAME_LIMIT: usize = MAX_MIXED_BATCH_BYTES + MAX_JOURNAL_BATCH * 84 + 32;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const PULL: u8 = 1;
const PUSH: u8 = 2;
const PAGE: u8 = 3;
const STORED: u8 = 4;
const TXT_RANGE: u8 = 5;
const TXT_DATA: u8 = 6;
const ASSET_INFO:u8=7;
const ASSET_MANIFEST:u8=8;
const ASSET_RANGE:u8=9;
const ASSET_DATA:u8=10;
const ASSET_LIST:u8=11;
const ASSET_PAGE:u8=12;
const BOOKMARK_LIST:u8=13;
const BOOKMARK_PAGE:u8=14;
const BOOKMARK_PUSH:u8=15;
const BOOKMARK_STORED:u8=16;

fn invalid(message: &str) -> Error { Error::Invalid(message.into()) }
fn tls_error(error: impl std::fmt::Display) -> Error { Error::Invalid(format!("LAN TLS: {error}")) }

/// No public web roots, custom verification, plaintext fallback or TLS 1.2.
/// The local pairing coordinator must independently provision the CA.
#[derive(Clone)]
pub struct LanClientTls(Arc<ClientConfig>);
impl LanClientTls {
    /// Explicit local DER trust root; no implicit public CA store.
    pub fn from_der(ca:Vec<u8>)->Result<Self>{Self::new(CertificateDer::from(ca))}
    pub fn new(ca: CertificateDer<'static>) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.add(ca).map_err(tls_error)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13]).map_err(tls_error)?
            .with_root_certificates(roots).with_no_client_auth();
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.resumption = rustls::client::Resumption::disabled();
        config.enable_early_data = false;
        Ok(Self(Arc::new(config)))
    }
}

/// The certificate authenticates the TLS endpoint. An additional enrolled
/// device proof is always required before any application request is handled.
#[derive(Clone)]
pub struct LanServerTls(Arc<ServerConfig>);
impl LanServerTls {
    /// Native provisioned leaf and unencrypted PKCS#8 private key DER.
    pub fn from_der(cert:Vec<u8>,key:Vec<u8>)->Result<Self>{
        Self::new(vec![CertificateDer::from(cert)],PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(key)))
    }
    pub fn new(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Self> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13]).map_err(tls_error)?
            .with_no_client_auth().with_single_cert(chain,key).map_err(tls_error)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.send_tls13_tickets = 0;
        config.max_early_data_size = 0;
        Ok(Self(Arc::new(config)))
    }
}

/// Explicit endpoint received from a locally approved configuration.
#[derive(Debug, Clone)]
pub struct LanEndpoint {
    pub address: SocketAddr,
    pub name: ServerName<'static>,
    pub device: DeviceId,
}

impl LanEndpoint {
    pub fn explicit(address:SocketAddr,name:String,device:DeviceId)->Result<Self>{
        let name=ServerName::try_from(name).map_err(tls_error)?;
        Ok(Self{address,name,device})
    }
}

/// Local-only network coordinator. Owns the caller-provided device key;
/// no private key serialization or filesystem persistence in this module.
pub struct LanPeer {
    runtime: RuntimeHandle,
    anchor: EnrollmentAnchor,
    device: DeviceId,
    key: SigningKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LanSyncReport {
    pub pages: usize,
    pub inserted: usize,
    pub duplicates: usize,
}

impl LanPeer {
    /// Local native credential loader; validates against existing enrollment.
    pub fn from_seed(runtime:RuntimeHandle,anchor:EnrollmentAnchor,device:DeviceId,seed:&[u8;32])->Result<Self>{
        Self::new(runtime,anchor,device,SigningKey::from_bytes(seed))
    }
    pub fn new(runtime: RuntimeHandle, anchor: EnrollmentAnchor, device: DeviceId, key: SigningKey) -> Result<Self> {
        let peer = Self { runtime, anchor, device, key };
        peer.members()?;
        Ok(peer)
    }

    fn members(&self) -> Result<(Uuid,Vec<EnrollmentEvidence>)> {
        let local = self.runtime.identity()?.wait()?;
        let origin = Uuid::parse_str(&local.origin_id).map_err(|_| invalid("invalid local origin"))?;
        let members = self.runtime.enrollment_members(self.anchor.clone())?.wait()?;
        if !members.iter().any(|e| e.context.device == self.device && e.context.origin == origin
            && e.context.device_key == self.key.verifying_key().to_bytes()) {
            return Err(invalid("LAN signer is not the enrolled local device"));
        }
        Ok((origin,members))
    }

    fn auth_message(&self, exporter: &[u8;32], initiator: DeviceId, responder: DeviceId, role: u8) -> Vec<u8> {
        let scope = self.anchor.scope();
        let mut msg = AUTH_DOMAIN.to_vec();
        msg.extend_from_slice(scope.library.as_bytes());
        msg.extend_from_slice(scope.epoch.as_bytes());
        msg.extend_from_slice(self.anchor.authority().0.as_bytes());
        msg.extend_from_slice(initiator.0.as_bytes());
        msg.extend_from_slice(responder.0.as_bytes());
        msg.push(role);
        msg.extend_from_slice(exporter);
        msg
    }

    fn verify_member(&self, members: &[EnrollmentEvidence], device: DeviceId, message: &[u8], signature: &[u8;64]) -> Result<()> {
        let member = members.iter().find(|e| e.context.device == device)
            .ok_or_else(|| invalid("unknown LAN device"))?;
        let key = VerifyingKey::from_bytes(&member.context.device_key).map_err(tls_error)?;
        key.verify_strict(message,&Signature::from_bytes(signature)).map_err(|_| invalid("LAN device authentication failed"))
    }

    fn connect(&self, tls: &LanClientTls, address: SocketAddr, name: ServerName<'static>, remote: DeviceId)
        -> Result<StreamOwned<ClientConnection,TcpStream>> {
        let (_,members) = self.members()?;
        if remote == self.device || !members.iter().any(|e| e.context.device == remote) {
            return Err(invalid("unknown or self LAN peer"));
        }
        let mut socket = TcpStream::connect_timeout(&address, IO_TIMEOUT)?;
        configure_socket(&socket)?;
        let mut conn = ClientConnection::new(tls.0.clone(),name).map_err(tls_error)?;
        while conn.is_handshaking() { conn.complete_io(&mut socket)?; }
        if conn.alpn_protocol() != Some(ALPN) { return Err(invalid("LAN protocol negotiation failed")); }
        let exporter = conn.export_keying_material([0u8;32],EXPORTER,None).map_err(tls_error)?;
        let mut stream = StreamOwned::new(conn,socket);
        let auth = self.auth_message(&exporter,self.device,remote,1);
        let mut hello = self.device.0.as_bytes().to_vec();
        hello.extend_from_slice(&self.key.sign(&auth).to_bytes());
        write_frame(&mut stream,&hello)?;
        let reply = read_frame(&mut stream,64)?;
        let signature: [u8;64] = reply.try_into().map_err(|_| invalid("invalid LAN auth response"))?;
        let auth = self.auth_message(&exporter,self.device,remote,2);
        self.verify_member(&members,remote,&auth,&signature)?;
        Ok(stream)
    }

    /// Handle one authenticated request on an accepted TCP connection.
    /// The caller controls listening address, concurrency and shutdown.
    pub fn serve_connection(&self, tls: &LanServerTls, mut socket: TcpStream) -> Result<()> {
        let (_,members) = self.members()?;
        configure_socket(&socket)?;
        let mut conn = ServerConnection::new(tls.0.clone()).map_err(tls_error)?;
        while conn.is_handshaking() { conn.complete_io(&mut socket)?; }
        if conn.alpn_protocol() != Some(ALPN) { return Err(invalid("LAN protocol negotiation failed")); }
        let exporter = conn.export_keying_material([0u8;32],EXPORTER,None).map_err(tls_error)?;
        let mut stream = StreamOwned::new(conn,socket);
        let hello = read_frame(&mut stream,80)?;
        if hello.len()!=80 { return Err(invalid("invalid LAN auth request")); }
        let remote = DeviceId(Uuid::from_slice(&hello[..16]).map_err(tls_error)?);
        if remote == self.device { return Err(invalid("self LAN peer")); }
        let signature: [u8;64] = hello[16..].try_into().map_err(|_| invalid("invalid LAN auth proof"))?;
        let auth = self.auth_message(&exporter,remote,self.device,1);
        self.verify_member(&members,remote,&auth,&signature)?;
        let response = self.auth_message(&exporter,remote,self.device,2);
        write_frame(&mut stream,&self.key.sign(&response).to_bytes())?;
        let request = read_frame(&mut stream,FRAME_LIMIT)?;
        match request.first() {
            Some(&PULL) if request.len()==27 => {
                let origin = Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let after = u64::from_be_bytes(request[17..25].try_into().map_err(|_| invalid("cursor"))?);
                let limit = u16::from_be_bytes(request[25..27].try_into().map_err(|_| invalid("limit"))?) as usize;
                if origin.is_nil() || after > MAX_INTEGER || !(1..=MAX_JOURNAL_BATCH).contains(&limit) {
                    return Err(invalid("invalid LAN page request"));
                }
                let page = self.runtime.signed_operation_page(self.anchor.clone(),origin,after,limit)?.wait()?;
                write_frame(&mut stream,&encode_batch(PAGE,&page,true)?)?;
            }
            Some(&TXT_RANGE) if request.len()==37 => {
                let origin=Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let seq=u64::from_be_bytes(request[17..25].try_into().map_err(|_|invalid("run sequence"))?);
                let offset=u64::from_be_bytes(request[25..33].try_into().map_err(|_|invalid("offset"))?);
                let length=u32::from_be_bytes(request[33..37].try_into().map_err(|_|invalid("length"))?) as usize;
                crate::transfer::check_range(offset,length)?;
                let bytes=self.runtime.shared_txt_range(self.anchor.clone(),crate::history::OpId{origin,seq},offset,length)?.wait()?;
                let mut reply=vec![TXT_DATA];
                reply.extend_from_slice(&offset.to_be_bytes());
                reply.extend_from_slice(&bytes);
                write_frame(&mut stream,&reply)?;
            }
            Some(&ASSET_LIST) if request.len()==19=>{
                let after=Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let limit=u16::from_be_bytes([request[17],request[18]]) as usize;
                let page=self.runtime.asset_page(self.anchor.clone(),after,limit)?.wait()?;
                let mut reply=vec![ASSET_PAGE];
                reply.extend_from_slice(&(page.manifests.len() as u16).to_be_bytes());
                for m in page.manifests{reply.extend(m.encode()?);}
                write_frame(&mut stream,&reply)?;
            }
            Some(&ASSET_INFO) if request.len()==17=>{
                let edition=Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let m=self.runtime.asset_manifest(self.anchor.clone(),edition)?.wait()?;
                let mut reply=vec![ASSET_MANIFEST];reply.extend(m.encode()?);write_frame(&mut stream,&reply)?;
            }
            Some(&ASSET_RANGE) if request.len()==61=>{
                let edition=Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let m=self.runtime.asset_manifest(self.anchor.clone(),edition)?.wait()?;
                if request[17..49]!=m.hash{return Err(invalid("asset hash mismatch"));}
                let offset=u64::from_be_bytes(request[49..57].try_into().map_err(|_|invalid("offset"))?);
                let len=u32::from_be_bytes(request[57..61].try_into().map_err(|_|invalid("length"))?) as usize;
                crate::media::range(offset,len,m.size)?;
                let data=self.runtime.asset_range(self.anchor.clone(),edition,offset,len)?.wait()?;
                let mut reply=vec![ASSET_DATA];reply.extend_from_slice(&offset.to_be_bytes());reply.extend(data);
                write_frame(&mut stream,&reply)?;
            }
            Some(&BOOKMARK_LIST) if request.len()==19=>{
                let after=Uuid::from_slice(&request[1..17]).map_err(tls_error)?;
                let limit=u16::from_be_bytes([request[17],request[18]]) as usize;
                let page=self.runtime.media_bookmark_page(self.anchor.clone(),self.device,after,limit)?.wait()?;
                write_frame(&mut stream,&bookmark::encode(BOOKMARK_PAGE,&page)?)?;
            }
            Some(&BOOKMARK_PUSH)=>{
                let page=bookmark::decode(&request,BOOKMARK_PUSH,crate::media_bookmark::BOOKMARK_PAGE_LIMIT,remote,Uuid::nil())?;
                let receipt=self.runtime.receive_media_bookmarks(self.anchor.clone(),remote,page)?.wait()?;
                let mut reply=vec![BOOKMARK_STORED];
                reply.extend_from_slice(&(receipt.updated as u16).to_be_bytes());
                reply.extend_from_slice(&(receipt.unchanged as u16).to_be_bytes());
                write_frame(&mut stream,&reply)?;
            }
            Some(&PUSH) => {
                let batch = decode_batch(&request,PUSH,false)?;
                let receipt = self.runtime.receive_signed_operations(self.anchor.clone(),batch)?.wait()?;
                let mut reply = vec![STORED];
                reply.extend_from_slice(&(receipt.inserted as u16).to_be_bytes());
                reply.extend_from_slice(&(receipt.duplicates as u16).to_be_bytes());
                write_frame(&mut stream,&reply)?;
            }
            _ => return Err(invalid("unknown LAN request")),
        }
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(())
    }

    pub fn pull_page(&self,tls:&LanClientTls,endpoint:&LanEndpoint,
        origin:Uuid,after:u64,limit:usize) -> Result<Vec<SignedOperation>> {
        if origin.is_nil() || after > MAX_INTEGER || !(1..=MAX_JOURNAL_BATCH).contains(&limit) {
            return Err(invalid("invalid LAN page request"));
        }
        let mut stream = self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
        let mut request = vec![PULL];
        request.extend_from_slice(origin.as_bytes());
        request.extend_from_slice(&after.to_be_bytes());
        request.extend_from_slice(&(limit as u16).to_be_bytes());
        write_frame(&mut stream,&request)?;
        let page = decode_batch(&read_frame(&mut stream,FRAME_LIMIT)?,PAGE,true)?;
        if page.len()>limit { return Err(invalid("LAN page exceeds requested limit")); }
        let mut last = after;
        for op in &page {
            let id = decode_mixed(self.anchor.scope(),&op.record).map_err(tls_error)?.id();
            if id.origin != origin || id.seq <= last { return Err(invalid("LAN page cursor or origin mismatch")); }
            last = id.seq;
        }
        Ok(page)
    }

    pub fn push_batch(&self,tls:&LanClientTls,endpoint:&LanEndpoint,
        batch:&[SignedOperation]) -> Result<JournalReceipt> {
        let request = encode_batch(PUSH,batch,false)?;
        let mut stream = self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
        write_frame(&mut stream,&request)?;
        let response = read_frame(&mut stream,5)?;
        if response.len()!=5 || response[0]!=STORED { return Err(invalid("invalid LAN storage receipt")); }
        let inserted = u16::from_be_bytes([response[1],response[2]]) as usize;
        let duplicates = u16::from_be_bytes([response[3],response[4]]) as usize;
        if inserted+duplicates!=batch.len() { return Err(invalid("LAN receipt count mismatch")); }
        Ok(JournalReceipt{inserted,duplicates})
    }

    /// First reconciliation route: rescan signed pages from sequence zero,
    /// avoiding a persisted high-water mark that could skip late gaps. Only
    /// verified storage receipts; not accepted-state or completeness proof.
    pub fn sync_from(&self,tls:&LanClientTls,endpoint:&LanEndpoint)
        -> Result<LanSyncReport> {
        self.sync_from_until(tls,endpoint,&|| false)
    }

    fn sync_from_until(&self,tls:&LanClientTls,endpoint:&LanEndpoint,stop:&impl Fn()->bool)
        -> Result<LanSyncReport> {
        let (local,members)=self.members()?;
        let mut report=LanSyncReport::default();
        for member in members {
            let origin=member.context.origin;
            if origin==local { continue; }
            let mut cursor=0;
            loop {
                if stop() { return Err(invalid("LAN synchronization cancelled")); }
                let page=self.pull_page(tls,endpoint,origin,cursor,MAX_JOURNAL_BATCH)?;
                if page.is_empty() { break; }
                if report.inserted+report.duplicates+page.len()>MAX_JOURNAL_RECORDS {
                    return Err(invalid("LAN sync capacity exceeded"));
                }
                cursor=decode_mixed(self.anchor.scope(),&page.last().ok_or_else(|| invalid("empty page"))?.record)
                    .map_err(tls_error)?.id().seq;
                let receipt=self.runtime.receive_signed_operations(self.anchor.clone(),page)?.wait()?;
                report.pages+=1;
                report.inserted+=receipt.inserted;
                report.duplicates+=receipt.duplicates;
            }
        }
        Ok(report)
    }

    /// Push all materialized signed pages except the target's own origin.
    /// Rescan on each pass so late gaps and lost receipts do not skip facts.
    pub fn sync_to(&self,tls:&LanClientTls,endpoint:&LanEndpoint)->Result<LanSyncReport> {
        self.sync_to_until(tls,endpoint,&|| false)
    }

    fn sync_to_until(&self,tls:&LanClientTls,endpoint:&LanEndpoint,stop:&impl Fn()->bool)->Result<LanSyncReport> {
        let (_,members)=self.members()?;
        if endpoint.device==self.device { return Err(invalid("cannot synchronize with self")); }
        let remote_origin=members.iter().find(|e|e.context.device==endpoint.device)
            .ok_or_else(||invalid("unknown LAN device"))?.context.origin;
        let mut report=LanSyncReport::default();
        for member in members {
            let origin=member.context.origin;
            if origin==remote_origin { continue; }
            let mut cursor=0;
            loop {
                if stop() { return Err(invalid("LAN synchronization cancelled")); }
                let page=self.runtime.signed_operation_page(self.anchor.clone(),origin,cursor,MAX_JOURNAL_BATCH)?.wait()?;
                if page.is_empty() { break; }
                if report.inserted+report.duplicates+page.len()>MAX_JOURNAL_RECORDS {
                    return Err(invalid("LAN sync capacity exceeded"));
                }
                let mut last=cursor;
                for op in &page {
                    let id=decode_mixed(self.anchor.scope(),&op.record).map_err(tls_error)?.id();
                    if id.origin!=origin || id.seq<=last {return Err(invalid("invalid local LAN page"));}
                    last=id.seq;
                }
                let receipt=self.push_batch(tls,endpoint,&page)?;
                cursor=last;
                report.pages+=1;
                report.inserted+=receipt.inserted;
                report.duplicates+=receipt.duplicates;
            }
        }
        Ok(report)
    }

    /// One explicit bidirectional pass; reports storage counts, not a proof
    /// that all devices are caught up. A failed second half can be retried.
    pub fn sync_both(&self,tls:&LanClientTls,endpoint:&LanEndpoint)->Result<LanExchangeReport> {
        self.sync_both_until(tls,endpoint,&||false)
    }

    fn sync_both_until(&self,tls:&LanClientTls,endpoint:&LanEndpoint,stop:&impl Fn()->bool)->Result<LanExchangeReport> {
        let received=self.sync_from_until(tls,endpoint,stop)?;
        let sent=self.sync_to_until(tls,endpoint,stop)?;
        Ok(LanExchangeReport{received,sent})
    }

}

fn configure_socket(socket:&TcpStream)->Result<()> {
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    socket.set_nodelay(true)?;
    Ok(())
}
fn write_frame(stream:&mut impl Write,bytes:&[u8])->Result<()> {
    if bytes.is_empty() || bytes.len()>FRAME_LIMIT { return Err(invalid("LAN frame length")); }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()?;
    Ok(())
}
fn read_frame(stream:&mut impl Read,max:usize)->Result<Vec<u8>> {
    let mut length=[0;4];stream.read_exact(&mut length)?;
    let len=u32::from_be_bytes(length) as usize;
    if len==0 || len>max || len>FRAME_LIMIT { return Err(invalid("LAN frame length")); }
    let mut bytes=vec![0;len];stream.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn encode_batch(kind:u8,batch:&[SignedOperation],allow_empty:bool)->Result<Vec<u8>> {
    if !batch.is_empty() || !allow_empty { SignedOperation::check_bounds(batch)?; }
    let mut bytes=vec![kind];
    bytes.extend_from_slice(&(batch.len() as u16).to_be_bytes());
    for op in batch {
        bytes.extend_from_slice(op.author.0.as_bytes());
        bytes.extend_from_slice(&op.signature);
        bytes.extend_from_slice(&(op.record.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&op.record);
    }
    Ok(bytes)
}
fn take<'a>(input:&mut &'a [u8],n:usize)->Result<&'a [u8]> {
    if n>input.len() { return Err(invalid("truncated LAN message")); }
    let (a,b)=input.split_at(n);*input=b;Ok(a)
}
fn decode_batch(mut input:&[u8],kind:u8,allow_empty:bool)->Result<Vec<SignedOperation>> {
    if take(&mut input,1)?!=[kind] { return Err(invalid("unexpected LAN message")); }
    let count=u16::from_be_bytes(take(&mut input,2)?.try_into().map_err(|_| invalid("count"))?) as usize;
    if count>MAX_JOURNAL_BATCH || (!allow_empty && count==0) { return Err(invalid("LAN batch count")); }
    let mut remaining=MAX_MIXED_BATCH_BYTES;
    let mut result=Vec::with_capacity(count);
    for _ in 0..count {
        let author=DeviceId(Uuid::from_slice(take(&mut input,16)?).map_err(tls_error)?);
        let signature=take(&mut input,64)?.try_into().map_err(|_| invalid("signature"))?;
        let len=u32::from_be_bytes(take(&mut input,4)?.try_into().map_err(|_| invalid("length"))?) as usize;
        if len==0 || len>MAX_MIXED_RECORD_BYTES || len>remaining { return Err(invalid("LAN record length")); }
        remaining-=len;
        result.push(SignedOperation{author,signature,record:take(&mut input,len)?.to_vec()});
    }
    if !input.is_empty() { return Err(invalid("trailing LAN message bytes")); }
    Ok(result)
}

mod service;
pub use service::{LanExchangeReport,LanListener,LanListenerStatus,LanSyncTask,LanSyncStatus};

mod transfer;

mod media;

pub use media::{ActiveAsset,AssetFailure,AssetSyncReport};


/// Signed public TLS trust root for an already enrolled device.
/// The stable certificate name is derived from its enrolled UUID, not IP.
pub const MAX_TLS_OFFER_BYTES:usize=16*1024+64+16+4;
pub fn device_tls_name(device:DeviceId)->String{format!("{}.homelibrary.invalid",device.0)}
fn tls_offer_message(anchor:&EnrollmentAnchor,body:&[u8])->Vec<u8>{
    let mut m=b"HomeLibrary/device-tls-root/v1\0".to_vec();
    let scope=anchor.scope();
    for id in [scope.library,scope.epoch,anchor.authority().0]{m.extend_from_slice(id.as_bytes());}
    m.extend_from_slice(body);m
}
impl LanPeer{
    pub fn device_id(&self)->DeviceId{self.device}
    pub fn signed_tls_root(&self,ca:&[u8])->Result<Vec<u8>>{
        self.members()?;
        if ca.is_empty()||ca.len()>16*1024{return Err(invalid("TLS root length"));}
        LanClientTls::from_der(ca.to_vec())?;
        let mut b=self.device.0.as_bytes().to_vec();
        b.extend_from_slice(&(ca.len() as u32).to_be_bytes());b.extend_from_slice(ca);
        let sig=self.key.sign(&tls_offer_message(&self.anchor,&b));b.extend_from_slice(&sig.to_bytes());Ok(b)
    }
    /// Check the exact enrolled signer, current scope and signature before
    /// using this certificate as the sole TLS root. No TOFU/public roots.
    pub fn tls_root_from_offer(&self,expected:DeviceId,offer:&[u8])->Result<Vec<u8>>{
        if !(85..=MAX_TLS_OFFER_BYTES).contains(&offer.len()){return Err(invalid("TLS root offer length"));}
        let device=DeviceId(Uuid::from_slice(&offer[..16]).map_err(tls_error)?);
        if device!=expected{return Err(invalid("TLS root device mismatch"));}
        let n=u32::from_be_bytes(offer[16..20].try_into().map_err(tls_error)?) as usize;
        if n==0||n>16*1024||offer.len()!=20+n+64{return Err(invalid("TLS root certificate length"));}
        let (_,members)=self.members()?;
        let sig=offer[20+n..].try_into().map_err(tls_error)?;
        self.verify_member(&members,device,&tls_offer_message(&self.anchor,&offer[..20+n]),&sig)?;
        let ca=offer[20..20+n].to_vec();LanClientTls::from_der(ca.clone())?;Ok(ca)
    }
    pub fn provisioned_endpoint(&self,address:SocketAddr,expected:DeviceId,offer:&[u8])->Result<(LanClientTls,LanEndpoint)>{
        if expected==self.device{return Err(invalid("self TLS endpoint"));}
        let ca=self.tls_root_from_offer(expected,offer)?;
        Ok((LanClientTls::from_der(ca)?,LanEndpoint::explicit(address,device_tls_name(expected),expected)?))
    }
}

mod bookmark;
pub use bookmark::BookmarkSyncReport;
