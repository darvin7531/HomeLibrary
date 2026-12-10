use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Result,history::LocalHistoryCommand,catalog::LocalCatalogCommand,
    replication::{EnrollmentAnchor,SharedLibraryJoin,DeviceId,SignedOperation}};
use ed25519_dalek::SigningKey;
use uuid::Uuid;

impl RuntimeHandle {
    pub fn join_shared_library(&self,anchor:EnrollmentAnchor,plan:SharedLibraryJoin)->Result<Ticket<()>> {
        if plan.members.len()>crate::replication::MAX_EPOCH_MEMBERS {
            return Err(crate::Error::Invalid("join roster capacity".into()));
        }
        self.submit(Lane::Control,move |lib|lib.join_shared_library(anchor,&plan))
    }
    // Local caller supplies a key for this command only; no key bytes are
    // serialized or stored by the runtime. Platform key lifecycle is future.
    pub fn append_signed_history(&self,anchor:EnrollmentAnchor,device:DeviceId,key:SigningKey,
        request:Uuid,command:LocalHistoryCommand)->Result<Ticket<SignedOperation>> {
        self.submit(Lane::Bulk,move |lib|lib.append_signed_history(anchor,device,&key,request,&command))
    }
    pub fn append_signed_catalog(&self,anchor:EnrollmentAnchor,device:DeviceId,key:SigningKey,
        request:Uuid,command:LocalCatalogCommand)->Result<Ticket<SignedOperation>> {
        self.submit(Lane::Bulk,move |lib|lib.append_signed_catalog(anchor,device,&key,request,&command))
    }
}
