//! First bounded TXT asset transfer contract.
use crate::{Error,Result,history::{OpId,TextSpace}};
use uuid::Uuid;

pub const MAX_SHARED_TXT_BYTES:u64=16*1024*1024;
pub const TXT_RANGE_BYTES:usize=256*1024;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct SharedTxt {
    pub run:OpId,
    pub space:TextSpace,
    pub work:Uuid,
    pub title:String,
}
pub(crate) fn check_range(offset:u64,length:usize)->Result<()> {
    if length==0 || length>TXT_RANGE_BYTES ||
        offset.checked_add(length as u64).is_none_or(|end|end>MAX_SHARED_TXT_BYTES) {
        return Err(Error::Invalid("invalid shared TXT range".into()));
    }
    Ok(())
}
