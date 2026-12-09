use super::Db;
use crate::{DurableJob, DurableJobPage, DurableJobState, Error, Result};
use rusqlite::{OptionalExtension, Row, params};

const SELECT: &str = "SELECT j.id,j.kind,j.title,j.cancelled,i.state,e.id,i.last_error
    FROM durable_job j LEFT JOIN import_job i ON i.id=j.id
    LEFT JOIN edition e ON i.hash=e.asset_hash";

fn read(row: &Row<'_>) -> rusqlite::Result<(DurableJob, bool, Option<String>)> {
    let cancelled: bool = row.get(3)?;
    let import_state: Option<String> = row.get(4)?;
    // A completed result is derived from the same atomic import transaction.
    let edition: Option<String> = row.get(5)?;
    let state = match (cancelled, import_state.as_deref()) {
        (true, _) => DurableJobState::Cancelled,
        (false, None) => DurableJobState::AwaitingSource,
        (false, Some("pending")) => DurableJobState::Pending,
        (false, Some("interrupted")) => DurableJobState::Interrupted,
        (false, Some("completed")) => DurableJobState::Completed,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let job = DurableJob {
        id: row.get(0)?, kind: row.get(1)?, title: row.get(2)?, state,
        edition_id: if state == DurableJobState::Completed { edition } else { None },
        error: row.get(6)?,
    };
    Ok((job, cancelled, import_state))
}

fn checked((job, cancelled, import_state): (DurableJob, bool, Option<String>)) -> Result<DurableJob> {
    if (cancelled && import_state.is_some()) ||
        (job.state == DurableJobState::Completed && job.edition_id.is_none()) {
        return Err(Error::Integrity("inconsistent durable job result".into()));
    }
    Ok(job)
}

impl Db {
    pub(crate) fn enqueue_import(&self, id: &str, title: &str) -> Result<DurableJob> {
        // Exclusive writer; a repeated request with the same ID and payload
        // returns the existing receipt. Never attach to a legacy import ID.
        self.conn.execute(
            "INSERT INTO durable_job(id,kind,title) SELECT ?1,'import_txt',?2
             WHERE NOT EXISTS (SELECT 1 FROM import_job WHERE id=?1)
             ON CONFLICT(id) DO NOTHING",
            params![id,title],
        )?;
        let job = self.durable_job(id)?;
        if job.kind != "import_txt" || job.title != title {
            return Err(Error::Invalid("durable job ID reused with different payload".into()));
        }
        Ok(job)
    }

    pub(crate) fn durable_job(&self, id: &str) -> Result<DurableJob> {
        let row = self.conn.query_row(&format!("{SELECT} WHERE j.id=?1"),[id],read)
            .optional()?.ok_or_else(|| Error::NotFound(format!("durable job {id}")))?;
        checked(row)
    }

    pub(crate) fn durable_jobs(&self, after: &str, limit: usize) -> Result<DurableJobPage> {
        let mut stmt = self.conn.prepare(&format!("{SELECT} WHERE j.id>?1 ORDER BY j.id LIMIT ?2"))?;
        let rows = stmt.query_map(params![after,(limit+1) as i64],read)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut jobs = rows.into_iter().map(checked).collect::<Result<Vec<_>>>()?;
        let more = jobs.len()>limit;
        if more { jobs.pop(); }
        let next_after = if more { jobs.last().map(|j| j.id.clone()) } else { None };
        Ok(DurableJobPage { jobs, next_after })
    }

    pub(crate) fn cancel_queued_import(&self, id: &str) -> Result<DurableJob> {
        let job = self.durable_job(id)?;
        match job.state {
            DurableJobState::Cancelled => return Ok(job),
            DurableJobState::AwaitingSource => {}
            _ => return Err(Error::Invalid("only a job awaiting source may be cancelled".into())),
        }
        let changed = self.conn.execute(
            "UPDATE durable_job SET cancelled=1 WHERE id=?1 AND cancelled=0
             AND NOT EXISTS (SELECT 1 FROM import_job WHERE id=?1)",[id])?;
        if changed != 1 { return Err(Error::Integrity("durable cancellation state changed".into())); }
        self.durable_job(id)
    }
}
