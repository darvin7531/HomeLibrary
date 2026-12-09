//! Explicit diagnostic session. Read the original verified source, never
//! use a sidecar to manufacture canonical facts.
use super::{Db,load_mixed};
mod revision_storage;
use crate::{Error,Result,history::Scope,mixed_journal::{
    MixedOperation,ShadowReplay,ShadowReplayUpdate,JournalIndexUpdate}};
impl Db{
    fn shadow_source(&self,scope:Scope)->Result<Vec<MixedOperation>>{
        let stamp=self.read_stamp()?;
        self.check_read_scope(scope)?;
        let ops=load_mixed(&self.conn,scope)?;
        if self.read_stamp()?!=stamp{
            return Err(Error::Integrity("source changed during shadow snapshot; retry".into()));
        }
        Ok(ops)
    }
    pub(crate) fn begin_shadow_replay(&self,scope:Scope)->Result<ShadowReplay>{
        ShadowReplay::bootstrap(scope,self.shadow_source(scope)?)
            .map_err(|e|Error::Integrity(format!("shadow replay: {e}")))
    }
    pub(crate) fn refresh_shadow_replay(&self,shadow:&mut ShadowReplay,index:&JournalIndexUpdate)->Result<ShadowReplayUpdate>{
        shadow.refresh_indexed(self.shadow_source(shadow.scope())?,index)
            .map_err(|e|Error::Integrity(format!("shadow replay: {e}")))
    }
}
