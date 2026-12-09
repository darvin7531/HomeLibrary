//! Explicit shadow build/verify. No primary schema migration, no writes to
//! authoritative evidence. One disposable scope index per root.
use super::{Db,read_records,usage,parse_uuid};
use crate::{DiskPolicy,Error,Result,history::{Scope,OpId},mixed_journal::{
    IndexedFact,JournalIndexReport,ReplayBudget,MixedError}};
use rusqlite::{Connection,OpenFlags,params,OptionalExtension};
use sha2::{Digest,Sha256};
use std::{fs,path::Path};
use uuid::Uuid;
mod update;

const NAME:&str=".journal-index.sqlite";
const SCHEMA:&str=include_str!("derived_index.sql");
const MAX_INDEX_BYTES:u64=256*1024*1024;
const PAGE_SIZE:u64=4096;

fn invalid(message:&str)->Error{Error::Integrity(format!("derived journal index: {message}"))}
fn regular(path:&Path)->Result<()>{
    if !fs::symlink_metadata(path)?.file_type().is_file(){return Err(invalid("expected regular file"));}
    Ok(())
}
fn check_size(conn:&Connection)->Result<u64>{
    let pages:i64=conn.pragma_query_value(None,"page_count",|r|r.get(0))?;
    let size:i64=conn.pragma_query_value(None,"page_size",|r|r.get(0))?;
    let pages=u64::try_from(pages).map_err(|_|invalid("negative page count"))?;
    let size=u64::try_from(size).map_err(|_|invalid("negative page size"))?;
    let bytes=pages.checked_mul(size).ok_or_else(||invalid("size overflow"))?;
    if size!=PAGE_SIZE||bytes>MAX_INDEX_BYTES{return Err(invalid("size limit"));}
    Ok(bytes)
}
// Exact expected schema, including the reverse and partial secondary
// indexes. Do not use any existing index as a query accelerator before
// checking both the schema and physical SQLite consistency.
fn check_structure(conn:&Connection)->Result<()>{
    type SchemaRow=(String,String,String,Option<String>);
    fn schema(conn:&Connection)->Result<Vec<SchemaRow>>{
        let mut stmt=conn.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name LIMIT 32")?;
        Ok(stmt.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?
            .collect::<std::result::Result<Vec<_>,_>>()?)
    }
    let expected=Connection::open_in_memory()?;
    expected.execute_batch(SCHEMA)?;
    if schema(conn)?!=schema(&expected)?{return Err(invalid("unexpected index schema"));}
    let integrity:String=conn.query_row("PRAGMA integrity_check",[],|r|r.get(0))?;
    if integrity!="ok"{return Err(invalid("SQLite index integrity check failed"));}
    let mut stmt=conn.prepare("PRAGMA foreign_key_check")?;
    if stmt.query([])?.next()?.is_some(){return Err(invalid("index foreign key violation"));}
    Ok(())
}
fn open_index(path:&Path,write:bool)->Result<Connection>{
    regular(path)?;
    if fs::metadata(path)?.len()>MAX_INDEX_BYTES{return Err(invalid("file size limit"));}
    let flags=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let conn=Connection::open_with_flags(path,flags)?;
    conn.pragma_update(None,"trusted_schema","OFF")?;
    let mode:String=conn.pragma_query_value(None,"journal_mode",|r|r.get(0))?;
    if !mode.eq_ignore_ascii_case("delete"){return Err(invalid("expected standalone index"));}
    check_size(&conn)?;
    Ok(conn)
}
fn uuid_bytes(id:Option<Uuid>)->Option<Vec<u8>>{id.map(|id|id.as_bytes().to_vec())}
#[derive(Debug,PartialEq,Eq)]
struct RowFact{
    tag:i64,digest:Vec<u8>,encoded:i64,value:i64,catalog_edges:i64,required:i64,
    entity_kind:Option<i64>,entity_id:Option<Vec<u8>>,run_origin:Option<Vec<u8>>,run_seq:Option<i64>,run_uuid:Option<Vec<u8>>,
}
impl RowFact{
    fn new(f:&IndexedFact,record:&[u8])->Self{
        Self{tag:f.tag,digest:Sha256::digest(record).to_vec(),encoded:record.len() as i64,
            value:f.value_bytes as i64,catalog_edges:f.catalog_edges as i64,required:f.edges.len() as i64,
            entity_kind:f.entity.map(|(kind,_)|kind),entity_id:uuid_bytes(f.entity.map(|(_,id)|id)),
            run_origin:uuid_bytes(f.run.map(|id|id.origin)),run_seq:f.run.map(|id|id.seq as i64),run_uuid:uuid_bytes(f.run_uuid)}
    }
    fn insert(&self,conn:&Connection,id:OpId)->Result<()>{
        conn.prepare_cached("INSERT INTO fact VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)")?
            .execute(params![id.origin.as_bytes().as_slice(),id.seq as i64,self.tag,&self.digest,self.encoded,
                self.value,self.catalog_edges,self.required,self.entity_kind,&self.entity_id,&self.run_origin,self.run_seq,&self.run_uuid])?;
        Ok(())
    }
    fn verify(&self,conn:&Connection,id:OpId)->Result<()>{
        let row=conn.prepare_cached("SELECT tag,digest,encoded_bytes,value_bytes,catalog_edges,required_edges,
            entity_kind,entity_id,run_origin,run_seq,run_uuid FROM fact WHERE origin=?1 AND seq=?2")?
            .query_row(params![id.origin.as_bytes().as_slice(),id.seq as i64],|r|Ok(Self{
                tag:r.get(0)?,digest:r.get(1)?,encoded:r.get(2)?,value:r.get(3)?,catalog_edges:r.get(4)?,required:r.get(5)?,
                entity_kind:r.get(6)?,entity_id:r.get(7)?,run_origin:r.get(8)?,run_seq:r.get(9)?,run_uuid:r.get(10)?
            })).optional()?;
        if row.as_ref()!=Some(self){return Err(invalid("fact mismatch"));}
        Ok(())
    }
}
fn check_edges(conn:&Connection,f:&IndexedFact,write:bool)->Result<()>{
    let id=f.id;
    if write{
        let mut stmt=conn.prepare_cached("INSERT INTO edge VALUES(?1,?2,?3,?4,?5)")?;
        for (target,flags) in &f.edges{
            stmt.execute(params![id.origin.as_bytes().as_slice(),id.seq as i64,target.origin.as_bytes().as_slice(),target.seq as i64,flags])?;
        }
    }else{
        let mut stmt=conn.prepare_cached("SELECT target_origin,target_seq,flags FROM edge WHERE origin=?1 AND seq=?2 ORDER BY target_origin,target_seq")?;
        let mut rows=stmt.query(params![id.origin.as_bytes().as_slice(),id.seq as i64])?;
        for (target,flags) in &f.edges{
            let row=rows.next()?.ok_or_else(||invalid("missing edge"))?;
            let origin:Vec<u8>=row.get(0)?;let seq:i64=row.get(1)?;let flag:i64=row.get(2)?;
            if parse_uuid(&origin)?!=target.origin||u64::try_from(seq).ok()!=Some(target.seq)||flag!=*flags{
                return Err(invalid("edge mismatch"));
            }
        }
        if rows.next()?.is_some(){return Err(invalid("extra edge"));}
    }
    Ok(())
}
fn manifest(conn:&Connection,r:&JournalIndexReport,write:bool)->Result<()>{
    if write{
        conn.execute("INSERT INTO manifest VALUES(1,2,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![r.scope.library.as_bytes().as_slice(),r.scope.epoch.as_bytes().as_slice(),r.source_digest.as_slice(),
                r.records as i64,r.encoded_bytes as i64,r.value_bytes as i64,r.catalog_edges as i64,r.required_edges as i64,
                r.catalog_records as i64,r.fits_replay_budget])?;
    }else{
        let matched:bool=conn.query_row("SELECT count(*)=1 FROM manifest WHERE singleton=1 AND version=2
            AND library=?1 AND epoch=?2 AND digest=?3 AND records=?4 AND encoded_bytes=?5 AND value_bytes=?6
            AND catalog_edges=?7 AND required_edges=?8 AND catalog_records=?9 AND fits_budget=?10",
            params![r.scope.library.as_bytes().as_slice(),r.scope.epoch.as_bytes().as_slice(),r.source_digest.as_slice(),
                r.records as i64,r.encoded_bytes as i64,r.value_bytes as i64,r.catalog_edges as i64,r.required_edges as i64,
                r.catalog_records as i64,r.fits_replay_budget],|row|row.get(0))?;
        let total:i64=conn.query_row("SELECT count(*) FROM manifest",[],|row|row.get(0))?;
        if !matched||total!=1{return Err(invalid("manifest mismatch or stale scope"));}
    }
    Ok(())
}
impl Db{
    fn scan_index(&self,scope:Scope,index:&Connection,write:bool,policy:Option<(DiskPolicy,&Path)>)
        ->Result<JournalIndexReport>{
        let stamp=self.read_stamp()?;
        self.check_read_scope(scope)?;
        let mut r=JournalIndexReport{scope,source_digest:[0;32],records:0,encoded_bytes:0,value_bytes:0,
            catalog_edges:0,required_edges:0,catalog_records:0,fits_replay_budget:true,index_bytes:0};
        let mut digest=Sha256::new();digest.update(b"HomeLibrary/derived-index/v1");
        digest.update(scope.library.as_bytes());digest.update(scope.epoch.as_bytes());
        let mut reference=ReplayBudget::default();
        // Streaming checked source cursor: no second payload inventory in RAM.
        // Each record and its bounded edge set is processed and dropped.
        read_records(&self.conn,scope,|record,op|{
            let f=IndexedFact::derive(scope,&op).map_err(|e|invalid(&e.to_string()))?;
            match reference.include(scope,&op){
                Ok(())=>{},Err(MixedError::Capacity)=>r.fits_replay_budget=false,
                Err(e)=>return Err(invalid(&e.to_string())),
            }
            let row=RowFact::new(&f,&record);
            if write{row.insert(index,f.id)?;}else{row.verify(index,f.id)?;}
            check_edges(index,&f,write)?;
            digest.update(f.id.origin.as_bytes());digest.update(f.id.seq.to_be_bytes());
            digest.update((record.len() as u32).to_be_bytes());digest.update(&row.digest);
            r.records+=1;r.encoded_bytes+=record.len();r.value_bytes+=f.value_bytes;
            r.catalog_edges+=f.catalog_edges;r.required_edges+=f.edges.len();
            r.catalog_records+=usize::from(f.entity.is_some());
            if let Some((policy,root))=policy
                && r.records.is_multiple_of(64){
                policy.check_limit(check_size(index)?)?;
                policy.check_space(root,1024*1024)?;
            }
            Ok(())
        })?;
        r.source_digest=digest.finalize().into();
        if reference.totals()!=(r.records,r.value_bytes,r.catalog_edges,r.required_edges,r.catalog_records>0){
            return Err(invalid("reference budget mismatch"));
        }
        let count:i64=index.query_row("SELECT count(*) FROM fact",[],|row|row.get(0))?;
        let edges:i64=index.query_row("SELECT count(*) FROM edge",[],|row|row.get(0))?;
        if count!=r.records as i64||edges!=r.required_edges as i64{return Err(invalid("index inventory mismatch"));}
        manifest(index,&r,write)?;
        r.index_bytes=check_size(index)?;
        if let Some((policy,_))=policy{policy.check_limit(r.index_bytes)?;}
        if self.read_stamp()?!=stamp{return Err(invalid("source changed during scan; retry"));}
        Ok(r)
    }
    pub(crate) fn rebuild_journal_index(&self,scope:Scope,root:&Path,policy:DiskPolicy)->Result<JournalIndexReport>{
        self.check_read_scope(scope)?;usage(&self.conn)?;
        let stamp=self.read_stamp()?;
        let path=root.join(NAME);
        // Never replace a database beneath an unresolved rollback journal
        // or WAL. A normal read-write update can recover a hot DELETE
        // journal; unexpected auxiliary files require explicit inspection.
        for suffix in ["-journal","-wal","-shm"]{
            match fs::symlink_metadata(root.join(format!("{NAME}{suffix}"))){
                Ok(_)=>return Err(invalid("unresolved index auxiliary file")),
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(e)=>return Err(e.into()),
            }
        }
        match fs::symlink_metadata(&path){
            Ok(m) if !m.file_type().is_file()=>return Err(invalid("index target is not a regular file")),
            Ok(_)=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into()),
        }
        policy.check_space(root,1024*1024)?;
        let temp=tempfile::Builder::new().prefix(".journal-index-build-").tempfile_in(root)?;
        let mut conn=Connection::open(temp.path())?;
        conn.pragma_update(None,"page_size",PAGE_SIZE as i64)?;
        conn.pragma_update(None,"journal_mode","DELETE")?;
        conn.pragma_update(None,"synchronous","FULL")?;
        conn.pragma_update(None,"foreign_keys","ON")?;
        conn.pragma_update(None,"max_page_count",(MAX_INDEX_BYTES/PAGE_SIZE) as i64)?;
        let tx=conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        let built=self.scan_index(scope,&tx,true,Some((policy,root)))?;
        tx.commit()?;
        check_structure(&conn)?;
        let checked=self.scan_index(scope,&conn,false,None)?;
        if built!=checked||self.read_stamp()?!=stamp{return Err(invalid("source or index changed before publication"));}
        conn.close().map_err(|(_,e)|e)?;
        temp.as_file().sync_all()?;
        // Atomic replacement of a disposable file. Old source is untouched.
        temp.persist(&path).map_err(|e|e.error)?;
        crate::storage::sync_dir(root)?;
        Ok(checked)
    }
    pub(crate) fn verify_journal_index(&self,scope:Scope,root:&Path)->Result<JournalIndexReport>{
        let path=root.join(NAME);
        let mut conn=open_index(&path,false)?;
        let tx=conn.transaction()?;
        check_structure(&tx)?;
        let report=self.scan_index(scope,&tx,false,None)?;
        tx.commit()?;
        Ok(report)
    }
}
