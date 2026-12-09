//! Validate the prospective scope inside the same immediate transaction.
//! Stream checked rows; do not build a second typed journal or projection.
use super::read_records;
use crate::{Error,Result,history::Scope,mixed_journal::ReplayBudget};
use rusqlite::{Connection,params};

pub(super) fn check_scope_budget(conn:&Connection,scope:Scope)->Result<()>{
    let has_catalog:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM history_operation
        WHERE library=?1 AND epoch=?2 AND substr(record,1,4)=X'484C4331')",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()],|r|r.get(0))?;
    // Every envelope has at most 162 distinct required IDs. For <=4096
    // pure-history rows the legacy worst-case edge ceiling cannot be hit.
    // Larger expanded scopes must check the same exact union as replay.
    if !has_catalog{
        let count:i64=conn.query_row("SELECT count(*) FROM history_operation WHERE library=?1 AND epoch=?2",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()],|r|r.get(0))?;
        if count<=4096{return Ok(());}
    }
    let mut budget=ReplayBudget::default();
    read_records(conn,scope,|_,op|{
        budget.include(scope,&op)
            .map_err(|e|Error::Invalid(format!("journal replay budget: {e}")))
    })?;
    Ok(())
}
