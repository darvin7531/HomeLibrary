//! Shadow append-only index refresh. No authoritative journal write, no
//! acceptance or projection update. Validate old subset before committing.
use super::*;
use crate::{history::MAX_JOURNAL_RECORDS,mixed_journal::JournalIndexUpdate};
use std::collections::{BTreeSet,VecDeque};

struct Inventory{
    report:JournalIndexReport,
    digest:Sha256,
    reference:ReplayBudget,
}
impl Inventory{
    fn new(scope:Scope)->Self{
        let mut digest=Sha256::new();
        digest.update(b"HomeLibrary/derived-index/v1");
        digest.update(scope.library.as_bytes());digest.update(scope.epoch.as_bytes());
        Self{report:JournalIndexReport{scope,source_digest:[0;32],records:0,encoded_bytes:0,
            value_bytes:0,catalog_edges:0,required_edges:0,catalog_records:0,
            fits_replay_budget:true,index_bytes:0},digest,reference:ReplayBudget::default()}
    }
    fn add(&mut self,op:&crate::mixed_journal::MixedOperation,f:&IndexedFact,row:&RowFact)->Result<()>{
        match self.reference.include(self.report.scope,op){
            Ok(())=>{},Err(MixedError::Capacity)=>self.report.fits_replay_budget=false,
            Err(e)=>return Err(invalid(&e.to_string())),
        }
        self.digest.update(f.id.origin.as_bytes());self.digest.update(f.id.seq.to_be_bytes());
        self.digest.update((row.encoded as u32).to_be_bytes());self.digest.update(&row.digest);
        let r=&mut self.report;
        r.records+=1;r.encoded_bytes+=row.encoded as usize;r.value_bytes+=f.value_bytes;
        r.catalog_edges+=f.catalog_edges;r.required_edges+=f.edges.len();
        r.catalog_records+=usize::from(f.entity.is_some());
        Ok(())
    }
    fn finish(mut self)->Result<JournalIndexReport>{
        let r=&mut self.report;
        r.source_digest=self.digest.finalize().into();
        if self.reference.totals()!=(r.records,r.value_bytes,r.catalog_edges,r.required_edges,r.catalog_records>0){
            return Err(invalid("reference budget mismatch"));
        }
        Ok(self.report)
    }
}

fn lookup_ids(conn:&Connection,sql:&str,first:&[u8],second:i64,reverse:bool)->Result<Vec<OpId>>{
    let mut stmt=conn.prepare_cached(sql)?;
    let mut rows=if reverse{stmt.query(params![first,second])?}else{stmt.query(params![second,first])?};
    let mut ids=Vec::new();
    while let Some(row)=rows.next()?{
        if ids.len()>=MAX_JOURNAL_RECORDS{return Err(invalid("reverse lookup capacity"));}
        let origin:Vec<u8>=row.get(0)?;let seq:i64=row.get(1)?;
        if seq<=0{return Err(invalid("invalid reverse lookup sequence"));}
        ids.push(OpId{origin:parse_uuid(&origin)?,seq:seq as u64});
    }
    Ok(ids)
}
fn affected(conn:&Connection,mut roots:BTreeSet<OpId>)->Result<BTreeSet<OpId>>{
    let mut queue=roots.iter().copied().collect::<VecDeque<_>>();
    while let Some(id)=queue.pop_front(){
        for dep in lookup_ids(conn,"SELECT origin,seq FROM edge INDEXED BY edge_reverse
            WHERE target_origin=?1 AND target_seq=?2",id.origin.as_bytes(),id.seq as i64,true)?{
            if roots.insert(dep){
                if roots.len()>MAX_JOURNAL_RECORDS{return Err(invalid("invalidation capacity"));}
                queue.push_back(dep);
            }
        }
    }
    Ok(roots)
}
impl Db{
    pub(crate) fn update_journal_index(&self,scope:Scope,root:&Path,policy:DiskPolicy)->Result<JournalIndexUpdate>{
        let stamp=self.read_stamp()?;
        self.check_read_scope(scope)?;
        let path=root.join(NAME);
        let mut conn=open_index(&path,true)?;
        conn.pragma_update(None,"foreign_keys","ON")?;
        conn.pragma_update(None,"synchronous","FULL")?;
        conn.pragma_update(None,"max_page_count",(MAX_INDEX_BYTES/PAGE_SIZE) as i64)?;
        policy.check_space(root,1024*1024)?;
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        check_structure(&tx)?;
        let count:i64=tx.query_row("SELECT count(*) FROM fact",[],|r|r.get(0))?;
        let edges:i64=tx.query_row("SELECT count(*) FROM edge",[],|r|r.get(0))?;
        let mut old=Inventory::new(scope);let mut current=Inventory::new(scope);
        let mut inserted=0usize;let mut roots=BTreeSet::new();let mut creations=BTreeSet::new();
        read_records(&self.conn,scope,|record,op|{
            let f=IndexedFact::derive(scope,&op).map_err(|e|invalid(&e.to_string()))?;
            let row=RowFact::new(&f,&record);
            let exists:bool=tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM fact WHERE origin=?1 AND seq=?2)")?
                .query_row(params![f.id.origin.as_bytes().as_slice(),f.id.seq as i64],|r|r.get(0))?;
            if exists{
                row.verify(&tx,f.id)?;check_edges(&tx,&f,false)?;
                old.add(&op,&f,&row)?;
            }else{
                row.insert(&tx,f.id)?;check_edges(&tx,&f,true)?;
                inserted+=1;roots.insert(f.id);
                if f.tag==11{creations.insert(f.entity.ok_or_else(||invalid("missing creation entity"))?);}
            }
            current.add(&op,&f,&row)?;
            if inserted>0&&current.report.records.is_multiple_of(64){
                policy.check_limit(check_size(&tx)?)?;
                policy.check_space(root,1024*1024)?;
            }
            Ok(())
        })?;
        let old=old.finish()?;let mut current=current.finish()?;
        // Every pre-existing fact must match an immutable source record.
        // Old subset digest and totals must match the old manifest, even
        // for arrivals whose key sorts before the previous maximum.
        if count!=old.records as i64||edges!=old.required_edges as i64{
            return Err(invalid("old index is not an immutable source subset"));
        }
        manifest(&tx,&old,false)?;
        if inserted>0{
            // A late competing creation can invalidate previously accepted
            // facts, not just waiters of the new creation.
            for (kind,entity) in creations{
                for id in lookup_ids(&tx,"SELECT origin,seq FROM fact INDEXED BY fact_entity
                    WHERE entity_kind IS NOT NULL AND entity_kind=?1 AND entity_id=?2 AND tag=11",
                    entity.as_bytes(),kind,false)?{roots.insert(id);}
            }
            tx.execute("DELETE FROM manifest",[])?;
            manifest(&tx,&current,true)?;
        }
        let affected=affected(&tx,roots)?;
        current.index_bytes=check_size(&tx)?;
        policy.check_limit(current.index_bytes)?;
        // Independent complete row/edge verification, not just aggregates.
        check_structure(&tx)?;
        let checked=self.scan_index(scope,&tx,false,None)?;
        if checked!=current||self.read_stamp()?!=stamp{
            return Err(invalid("source or updated index changed before commit"));
        }
        tx.commit()?;
        Ok(JournalIndexUpdate{report:checked,inserted,affected})
    }
}
