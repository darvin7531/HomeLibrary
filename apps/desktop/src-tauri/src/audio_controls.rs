//! Shared native playback-control input policy. Units are explicit.
use crate::CommandResult;
pub const SPEEDS:[u64;9]=[50,75,100,125,150,175,200,250,300];
pub const SLEEP_MINUTES:[u64;7]=[0,5,10,15,30,45,60];
pub fn speed(value:Option<u64>)->CommandResult<u64>{
 value.filter(|v|SPEEDS.contains(v)).ok_or_else(||"unsupported audio speed".into())
}
pub fn sleep(value:Option<u64>)->CommandResult<u64>{
 value.filter(|v|SLEEP_MINUTES.contains(v)).ok_or_else(||"unsupported sleep timer".into())
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn validates_speed_and_sleep_units(){
  for n in SPEEDS{assert_eq!(speed(Some(n)).unwrap(),n);}
  for n in SLEEP_MINUTES{assert_eq!(sleep(Some(n)).unwrap(),n);}
  for n in [0,1,99,301,u64::MAX]{assert!(speed(Some(n)).is_err());}
  for n in [1,59,61,u64::MAX]{assert!(sleep(Some(n)).is_err());}
  assert!(speed(None).is_err());assert!(sleep(None).is_err());
 }
}
