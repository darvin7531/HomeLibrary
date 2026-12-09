//! Checked read-only inventory, no dependency pruning or retained-cap change.
use super::{read_records,usage,Db,MAX_JOURNAL_BYTES};
use crate::{Error,Result,catalog::{MAX_CATALOG_EDGES,MAX_CATALOG_VALUE_BYTES},
    history::{MAX_JOURNAL_RECORDS,MAX_JOURNAL_SCOPES,MAX_HISTORY_DRAFTS,MAX_HISTORY_PRODUCERS},
    mixed_journal::{RetentionInventory,RetentionUsage,RetainedScope,RetainedLocalRows,RetainedOrigin,
        IndexedFact,ReplayBudget,MixedError,MAX_MIXED_EDGES}};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::collections::BTreeMap;

fn invalid(message:&str)->Error{Error::Integrity(format!("retention inventory: {message}"))}
fn local_counts(conn:&Connection,scope:Option<crate::history::Scope>)->Result<RetainedLocalRows>{
    // Static internal table names only. Count all rows, including archived
    // obligations; counts do not validate local binding contents.
    let count=|table:&str|->Result<usize>{
        let n:i64=if let Some(s)=scope{
            conn.query_row(&format!("SELECT count(*) FROM {table} WHERE library=?1 AND epoch=?2"),
                params![s.library.as_bytes().as_slice(),s.epoch.as_bytes().as_slice()],|r|r.get(0))?
        }else{conn.query_row(&format!("SELECT count(*) FROM {table}"),[],|r|r.get(0))?};
        usize::try_from(n).map_err(|_|invalid("invalid local count"))
    };
    Ok(RetainedLocalRows{requests:count("history_local_request")?,
        catalog_bindings:count("catalog_local_request")?,freezes:count("history_freeze")?,
        drafts:count("history_draft")?,producers:count("history_producer")?,txt_links:count("txt_catalog_link")?})
}
impl Db{
    pub(crate) fn retention_inventory(&self)->Result<RetentionInventory>{
        let stamp=self.read_stamp()?;
        let entries=self.checked_scopes()?;
        let (records,encoded_bytes)=usage(&self.conn)?;
        let local=local_counts(&self.conn,None)?;
        if local.requests>MAX_JOURNAL_RECORDS||local.catalog_bindings>local.requests||
            local.freezes>local.requests||local.drafts>MAX_HISTORY_DRAFTS||
            local.producers>MAX_HISTORY_PRODUCERS||local.txt_links>MAX_JOURNAL_RECORDS{
            return Err(invalid("local row capacity exceeded"));
        }
        let mut result=RetentionInventory{
            records:RetentionUsage{used:records,limit:MAX_JOURNAL_RECORDS},
            encoded_bytes:RetentionUsage{used:encoded_bytes,limit:MAX_JOURNAL_BYTES},
            scopes:RetentionUsage{used:entries.len(),limit:MAX_JOURNAL_SCOPES},
            drafts:RetentionUsage{used:local.drafts,limit:MAX_HISTORY_DRAFTS},
            producers:RetentionUsage{used:local.producers,limit:MAX_HISTORY_PRODUCERS},
            entries:Vec::new()};
        let mut counted=RetainedLocalRows::default();
        for entry in entries{
            let scope=entry.scope;
            let mut r=RetainedScope{entry,source_digest:[0;32],records:0,encoded_bytes:0,
                history_records:0,catalog_records:0,shared_decisions:0,origins:BTreeMap::new(),
                metadata:RetentionUsage{used:0,limit:MAX_CATALOG_VALUE_BYTES},
                catalog_edges:RetentionUsage{used:0,limit:MAX_CATALOG_EDGES},
                required_edges:0,semantic_edges:0,transport_edges:0,mixed_edge_limit:None,
                fits_replay_budget:true,local:local_counts(&self.conn,Some(scope))?};
            let mut reference=ReplayBudget::default();
            let mut digest=Sha256::new();
            digest.update(b"HomeLibrary/retention-inventory/v1");
            digest.update(scope.library.as_bytes());digest.update(scope.epoch.as_bytes());
            // Canonical row digest/key validation is inherited from read_records.
            // Only counters and per-origin sequences survive each iteration.
            read_records(&self.conn,scope,|record,op|{
                let f=IndexedFact::derive(scope,&op).map_err(|e|invalid(&e.to_string()))?;
                match reference.include(scope,&op){
                    Ok(())=>{},Err(MixedError::Capacity)=>r.fits_replay_budget=false,
                    Err(e)=>return Err(invalid(&e.to_string())),
                }
                r.records+=1;r.encoded_bytes+=record.len();
                r.catalog_records+=usize::from(f.entity.is_some());
                r.history_records+=usize::from(f.entity.is_none());
                r.shared_decisions+=usize::from(f.tag==5);
                r.metadata.used+=f.value_bytes;r.catalog_edges.used+=f.catalog_edges;
                r.required_edges+=f.edges.len();
                r.semantic_edges+=f.edges.values().filter(|v|**v&1!=0).count();
                r.transport_edges+=f.edges.values().filter(|v|**v&2!=0).count();
                let origin=r.origins.entry(f.id.origin).or_insert_with(RetainedOrigin::default);
                origin.records+=1;origin.highest=f.id.seq;
                if origin.stored_prefix.checked_add(1)==Some(f.id.seq){origin.stored_prefix=f.id.seq;}
                digest.update(f.id.origin.as_bytes());digest.update(f.id.seq.to_be_bytes());
                digest.update((record.len() as u32).to_be_bytes());digest.update(Sha256::digest(&record));
                Ok(())
            })?;
            r.source_digest=digest.finalize().into();
            r.mixed_edge_limit=(r.catalog_records>0).then_some(MAX_MIXED_EDGES);
            if reference.totals()!=(r.records,r.metadata.used,r.catalog_edges.used,r.required_edges,r.catalog_records>0){
                return Err(invalid("reference budget mismatch"));
            }
            counted.requests+=r.local.requests;counted.catalog_bindings+=r.local.catalog_bindings;
            counted.freezes+=r.local.freezes;counted.drafts+=r.local.drafts;
            counted.producers+=r.local.producers;counted.txt_links+=r.local.txt_links;
            result.entries.push(r);
        }
        if counted!=local||result.entries.iter().map(|r|r.records).sum::<usize>()!=records||
            result.entries.iter().map(|r|r.encoded_bytes).sum::<usize>()!=encoded_bytes{
            return Err(invalid("scope inventory mismatch"));
        }
        if self.read_stamp()?!=stamp{return Err(invalid("source changed during scan; retry"));}
        Ok(result)
    }
}
