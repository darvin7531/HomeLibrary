use homelibrary_core::{Runtime,RuntimeConfig,lan::LanPeer,pairing::{self,Offer,Request}};
use uuid::Uuid;
#[test]
fn reviewed_two_device_bootstrap_and_signed_grant_roundtrip(){
 let a=tempfile::tempdir().unwrap();let b=tempfile::tempdir().unwrap();
 let owner=Runtime::start(a.path(),RuntimeConfig::default()).unwrap();let guest=Runtime::start(b.path(),RuntimeConfig::default()).unwrap();
 let h=owner.handle();let g=guest.handle();
 let i=h.identity().unwrap().wait().unwrap();let j=g.identity().unwrap().wait().unwrap();
 let scope=h.init_history().unwrap().wait().unwrap();
 let authority=[1;32];let owner_seed=[2;32];let guest_seed=[3;32];
 let offer=Offer::new(scope,Uuid::parse_str(&i.profile_id).unwrap(),&authority).unwrap();
 assert_eq!(Offer::decode(&offer.encode()).unwrap(),offer);
 let anchor=offer.anchor().unwrap();h.initialize_enrollment(anchor.clone()).unwrap().wait().unwrap();
 let own=Request::new(offer,Uuid::parse_str(&i.origin_id).unwrap(),&owner_seed).unwrap();
 let own_e=pairing::commit_request(&h,&own,&authority).unwrap();
 let req=Request::new(offer,Uuid::parse_str(&j.origin_id).unwrap(),&guest_seed).unwrap();
 let req=Request::decode(&req.encode()).unwrap();
 assert!(req.owns(&guest_seed));assert!(!req.owns(&owner_seed));
 let mut corrupted=req.encode();corrupted[200]^=1;assert!(Request::decode(&corrupted).is_err());
 let candidate=req.approve(&authority).unwrap();
 assert!(req.approve(&owner_seed).is_err());
 let grant=pairing::grant(offer,&own_e,&candidate,&authority).unwrap();
 let mut tampered=grant.clone();tampered[48]^=1;assert!(pairing::read_grant(&tampered,&req).is_err());
 assert!(pairing::read_grant(&grant,&own).is_err());
 pairing::commit_request(&h,&req,&authority).unwrap();pairing::commit_request(&h,&req,&authority).unwrap();
 let plan=pairing::read_grant(&grant,&req).unwrap();
 g.join_shared_library(anchor.clone(),plan.clone()).unwrap().wait().unwrap();
 g.join_shared_library(anchor.clone(),plan).unwrap().wait().unwrap();
 assert_eq!(g.identity().unwrap().wait().unwrap().profile_id,i.profile_id);
 assert_eq!(g.enrollment_members(anchor.clone()).unwrap().wait().unwrap().len(),2);
 LanPeer::from_seed(h.clone(),anchor.clone(),own.context.device,&owner_seed).unwrap();
 LanPeer::from_seed(g.clone(),anchor.clone(),req.context.device,&guest_seed).unwrap();
 let third=Request::new(offer,Uuid::new_v4(),&[4;32]).unwrap();
 assert!(pairing::commit_request(&h,&third,&authority).is_err());
 owner.shutdown().unwrap();guest.shutdown().unwrap();
}
