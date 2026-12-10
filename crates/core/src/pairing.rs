//! Offline, explicitly reviewed two-node bootstrap. Public packets only.
use crate::{Error,Result,RuntimeHandle,history::Scope,replication::{AuthorityId,DeviceId,EnrollmentAnchor,EnrollmentContext,EnrollmentEvidence,EnrollmentSigner,SharedLibraryJoin,check_enrollment,enrollment_signing_message}};
use ed25519_dalek::{SigningKey,VerifyingKey,Signature,Signer};
use sha2::{Sha256,Digest};
use uuid::Uuid;
const OFFER:usize=96;
const REQUEST:usize=256;
const GRANT:usize=96+2*224+64;
fn bad(s:&str)->Error{Error::Invalid(format!("pairing: {s}"))}
fn id(b:&[u8])->Result<Uuid>{let v=Uuid::from_slice(b).map_err(|_|bad("UUID"))?;if v.is_nil(){return Err(bad("nil UUID"));}Ok(v)}
fn arr<const N:usize>(b:&[u8])->Result<[u8;N]>{b.try_into().map_err(|_|bad("packet length"))}
fn hash(domain:&[u8],bytes:&[u8])->[u8;32]{let mut h=Sha256::new();h.update(domain);h.update(bytes);h.finalize().into()}
pub fn fingerprint(bytes:&[u8])->String{hash(b"HomeLibrary/pairing-review/v1\0",bytes).iter().map(|b|format!("{b:02x}")).collect()}
pub fn random_seed()->Result<[u8;32]>{let mut b=[0;32];rustls::crypto::aws_lc_rs::default_provider().secure_random.fill(&mut b).map_err(|_|bad("system random source"))?;Ok(b)}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Offer{pub scope:Scope,pub authority:AuthorityId,pub profile:Uuid,pub authority_key:[u8;32]}
impl Offer{
 pub fn anchor(&self)->Result<EnrollmentAnchor>{EnrollmentAnchor::new(self.scope,self.authority,self.authority_key).map_err(|e|bad(&e.to_string()))}
 pub fn encode(&self)->Vec<u8>{let mut b=Vec::with_capacity(OFFER);for u in [self.scope.library,self.scope.epoch,self.authority.0,self.profile]{b.extend_from_slice(u.as_bytes());}b.extend_from_slice(&self.authority_key);b}
 pub fn decode(b:&[u8])->Result<Self>{if b.len()!=OFFER{return Err(bad("offer length"));}let o=Self{scope:Scope{library:id(&b[..16])?,epoch:id(&b[16..32])?},authority:AuthorityId(id(&b[32..48])?),profile:id(&b[48..64])?,authority_key:arr(&b[64..])?};o.anchor()?;Ok(o)}
 pub fn new(scope:Scope,profile:Uuid,seed:&[u8;32])->Result<Self>{let o=Self{scope,profile,authority:AuthorityId(Uuid::new_v4()),authority_key:SigningKey::from_bytes(seed).verifying_key().to_bytes()};Self::decode(&o.encode())}
}
#[derive(Debug,Clone,Copy)]
pub struct Request{pub offer:Offer,pub context:EnrollmentContext,pub signature:[u8;64]}
impl Request{
 pub fn new(offer:Offer,origin:Uuid,seed:&[u8;32])->Result<Self>{
  let key=SigningKey::from_bytes(seed);let context=EnrollmentContext{scope:offer.scope,authority:offer.authority,device:DeviceId(Uuid::new_v4()),origin,device_key:key.verifying_key().to_bytes(),challenge:random_seed()?,transcript_hash:hash(b"HomeLibrary/pairing-offer/v1\0",&offer.encode())};
  let signature=key.sign(&enrollment_signing_message(&offer.anchor()?,&context,EnrollmentSigner::Device).map_err(|e|bad(&e.to_string()))?).to_bytes();
  Ok(Self{offer,context,signature})
 }
 pub fn encode(&self)->Vec<u8>{let mut b=self.offer.encode();b.extend_from_slice(self.context.device.0.as_bytes());b.extend_from_slice(self.context.origin.as_bytes());b.extend_from_slice(&self.context.device_key);b.extend_from_slice(&self.context.challenge);b.extend_from_slice(&self.signature);b}
 pub fn decode(b:&[u8])->Result<Self>{
  if b.len()!=REQUEST{return Err(bad("request length"));}let offer=Offer::decode(&b[..OFFER])?;
  let context=EnrollmentContext{scope:offer.scope,authority:offer.authority,device:DeviceId(id(&b[96..112])?),origin:id(&b[112..128])?,device_key:arr(&b[128..160])?,challenge:arr(&b[160..192])?,transcript_hash:hash(b"HomeLibrary/pairing-offer/v1\0",&offer.encode())};
  let r=Self{offer,context,signature:arr(&b[192..])?};r.verify()?;Ok(r)
 }
 pub fn verify(&self)->Result<()>{
  if self.context.transcript_hash!=hash(b"HomeLibrary/pairing-offer/v1\0",&self.offer.encode()){return Err(bad("offer mismatch"));}
  let message=enrollment_signing_message(&self.offer.anchor()?,&self.context,EnrollmentSigner::Device).map_err(|e|bad(&e.to_string()))?;
  VerifyingKey::from_bytes(&self.context.device_key).map_err(|_|bad("device key"))?.verify_strict(&message,&Signature::from_bytes(&self.signature)).map_err(|_|bad("device signature"))
 }
 pub fn approve(&self,owner:&[u8;32])->Result<EnrollmentEvidence>{
  self.verify()?;let anchor=self.offer.anchor()?;let key=SigningKey::from_bytes(owner);
  if key.verifying_key().to_bytes()!=self.offer.authority_key{return Err(bad("wrong owner key"));}
  let sig=key.sign(&enrollment_signing_message(&anchor,&self.context,EnrollmentSigner::Authority).map_err(|e|bad(&e.to_string()))?).to_bytes();
  let e=EnrollmentEvidence{context:self.context,device_signature:self.signature,authority_signature:sig};
  check_enrollment(&anchor,&self.context,&e).map_err(|e|bad(&e.to_string()))?;Ok(e)
 }
 pub fn owns(&self,seed:&[u8;32])->bool{SigningKey::from_bytes(seed).verifying_key().to_bytes()==self.context.device_key}
}
fn entry(offer:Offer,e:&EnrollmentEvidence)->Result<Vec<u8>>{
 let r=Request{offer,context:e.context,signature:e.device_signature};r.verify()?;
 check_enrollment(&offer.anchor()?,&e.context,e).map_err(|e|bad(&e.to_string()))?;
 let mut b=r.encode().split_off(OFFER);b.extend_from_slice(&e.authority_signature);Ok(b)
}
fn grant_message(b:&[u8])->Vec<u8>{let mut m=b"HomeLibrary/pairing-grant/v1\0".to_vec();m.extend_from_slice(b);m}
/// Owner first, invited device second. Signature covers both exact proofs,
/// the offer/profile and order; no unsigned roster or profile substitution.
pub fn grant(offer:Offer,owner:&EnrollmentEvidence,guest:&EnrollmentEvidence,seed:&[u8;32])->Result<Vec<u8>>{
 let key=SigningKey::from_bytes(seed);
 if key.verifying_key().to_bytes()!=offer.authority_key{return Err(bad("wrong authority key"));}
 let plan=SharedLibraryJoin{profile:offer.profile,local:guest.context,members:vec![*owner,*guest]};
 plan.validate(&offer.anchor()?).map_err(|e|bad(&e.to_string()))?;
 let mut b=offer.encode();b.extend(entry(offer,owner)?);b.extend(entry(offer,guest)?);
 let sig=key.sign(&grant_message(&b));b.extend_from_slice(&sig.to_bytes());Ok(b)
}
pub fn read_grant(bytes:&[u8],request:&Request)->Result<SharedLibraryJoin>{
 if bytes.len()!=GRANT{return Err(bad("grant length"));}
 let offer=Offer::decode(&bytes[..OFFER])?;
 if offer!=request.offer{return Err(bad("foreign offer"));}
 VerifyingKey::from_bytes(&offer.authority_key).map_err(|_|bad("authority key"))?.verify_strict(&grant_message(&bytes[..GRANT-64]),&Signature::from_bytes(&arr(&bytes[GRANT-64..])?)).map_err(|_|bad("grant signature"))?;
 let mut members=Vec::new();
 for part in bytes[OFFER..GRANT-64].chunks_exact(224){
  let mut raw=offer.encode();raw.extend_from_slice(&part[..160]);let req=Request::decode(&raw)?;
  members.push(EnrollmentEvidence{context:req.context,device_signature:req.signature,authority_signature:arr(&part[160..])?});
 }
 if members[1].context!=request.context||members[1].device_signature!=request.signature{return Err(bad("grant is for another request"));}
 let plan=SharedLibraryJoin{profile:offer.profile,local:request.context,members};plan.validate(&offer.anchor()?).map_err(|e|bad(&e.to_string()))?;Ok(plan)
}
pub fn commit_request(h:&RuntimeHandle,request:&Request,seed:&[u8;32])->Result<EnrollmentEvidence>{
 let evidence=request.approve(seed)?;let anchor=request.offer.anchor()?;
 let members=h.enrollment_members(anchor.clone())?.wait()?;
 if let Some(old)=members.iter().find(|e|e.context==request.context){
  if old.device_signature==evidence.device_signature&&old.authority_signature==evidence.authority_signature{return Ok(evidence);}
  return Err(bad("conflicting committed proof"));
 }
 if members.len()>=2{return Err(bad("two-device bootstrap already complete"));}
 h.begin_enrollment(anchor.clone(),request.context,600)?.wait()?;
 h.commit_enrollment(anchor,request.context,evidence)?.wait()?;Ok(evidence)
}
