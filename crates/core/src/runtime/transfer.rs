use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Book,Error,Result,history::OpId,replication::EnrollmentAnchor,
    transfer::{SharedTxt,MAX_SHARED_TXT_BYTES,check_range}};
impl RuntimeHandle {
    pub fn shared_txt(&self,anchor:EnrollmentAnchor,run:OpId)->Result<Ticket<SharedTxt>> {
        self.submit(Lane::Control,move|lib|lib.shared_txt(anchor,run))
    }
    pub fn shared_txt_range(&self,anchor:EnrollmentAnchor,run:OpId,offset:u64,length:usize)->Result<Ticket<Vec<u8>>> {
        check_range(offset,length)?;
        self.submit(Lane::Bulk,move|lib|lib.shared_txt_range(anchor,run,offset,length))
    }
    pub fn install_shared_txt(&self,anchor:EnrollmentAnchor,run:OpId,data:Vec<u8>)->Result<Ticket<Book>> {
        if data.is_empty()||data.len() as u64>MAX_SHARED_TXT_BYTES{return Err(Error::Invalid("shared TXT size".into()));}
        self.submit(Lane::Bulk,move|lib|lib.install_shared_txt(anchor,run,&data))
    }
    pub fn read_shared_txt(&self,anchor:EnrollmentAnchor,run:OpId)->Result<Ticket<String>> {
        self.submit(Lane::Bulk,move|lib|lib.read_shared_txt(anchor,run))
    }
}
