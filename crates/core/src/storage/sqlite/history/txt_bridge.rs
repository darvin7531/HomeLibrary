use super::{usage,check_room,load_mixed,parse_uuid,decoded_mixed,
    local::{identity_uuid,local_prefix,next_sequence,insert_local},catalog_local::{binding,retry}};
use crate::{Error,Result,catalog::{EntityId,EntityKind,Field,Value,Fields,CatalogEvent,CatalogFact},
    history::{Scope,TextSpace,OpId,MAX_JOURNAL_RECORDS,Operation,Event,OP_SCHEMA,RunKind,encode_operation},
    mixed_journal::{CatalogSharedChoice,TxtCatalogLink,MixedOperation,CatalogEnvelope,CATALOG_ENVELOPE_SCHEMA,encode_mixed,replay_mixed}};
use crate::storage::sqlite::Db;
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use sha2::{Digest,Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

struct Physical{space:TextSpace,work:Uuid,title:String}
fn physical(conn:&Connection,edition:Uuid)->Result<Physical>{
    let (work,title,hash,len):(String,String,String,i64)=conn.query_row(
        "SELECT w.id,w.title,a.hash,a.bytes FROM edition e JOIN work w ON w.id=e.work_id
        JOIN asset a ON a.hash=e.asset_hash WHERE e.id=?1 AND e.format='txt'",
        [edition.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
        .optional()?.ok_or_else(||Error::NotFound(edition.to_string()))?;
    if hash.len()!=64||len<=0{return Err(Error::Integrity("invalid TXT coordinate".into()));}
    let mut resource_hash=[0u8;32];
    for (i,pair) in hash.as_bytes().as_chunks::<2>().0.iter().enumerate(){
        let text=std::str::from_utf8(pair).map_err(|_|Error::Integrity("invalid asset hash".into()))?;
        resource_hash[i]=u8::from_str_radix(text,16).map_err(|_|Error::Integrity("invalid asset hash".into()))?;
    }
    Ok(Physical{space:TextSpace{edition,resource_hash,byte_len:len as u64},work:identity_uuid(&work)?,title})
}
fn entity(kind:EntityKind,id:Uuid)->EntityId{EntityId{kind,id}}
fn fingerprints(scope:Scope,p:&Physical,requests:[Uuid;2])->[[u8;32];2]{
    let mut h=Sha256::new();h.update(b"HomeLibrary/txt-publication/v1");
    h.update(scope.library.as_bytes());h.update(scope.epoch.as_bytes());
    h.update(p.work.as_bytes());h.update(p.space.edition.as_bytes());
    h.update(p.space.resource_hash);h.update(p.space.byte_len.to_be_bytes());
    h.update((p.title.len() as u64).to_be_bytes());h.update(p.title.as_bytes());
    for r in requests{h.update(r.as_bytes());}
    let seed=h.finalize();
    [0u8,1].map(|index|{let mut h=Sha256::new();h.update(seed);h.update([index]);h.finalize().into()})
}
struct Stored{work:Uuid,hash:[u8;32],len:u64,origin:Uuid,requests:[Uuid;2]}
fn stored(conn:&Connection,scope:Scope,edition:Uuid)->Result<Option<Stored>>{
    let row=conn.query_row("SELECT work_id,resource_hash,byte_len,origin,work_request,edition_request
        FROM txt_catalog_link WHERE library=?1 AND epoch=?2 AND edition_id=?3",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),edition.to_string()],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,i64>(2)?,
            r.get::<_,Vec<u8>>(3)?,r.get::<_,Vec<u8>>(4)?,r.get::<_,Vec<u8>>(5)?))).optional()?;
    row.map(|(work,hash,len,origin,a,b)|Ok(Stored{
        work:identity_uuid(&work)?,hash:hash.try_into().map_err(|_|Error::Integrity("invalid link hash".into()))?,
        len:u64::try_from(len).map_err(|_|Error::Integrity("invalid link length".into()))?,
        origin:parse_uuid(&origin)?,requests:[parse_uuid(&a)?,parse_uuid(&b)?]})).transpose()
}
fn work_fields(p:&Physical)->Fields{BTreeMap::from([(Field::Title,Value::Text(p.title.clone()))])}
fn checked_link(conn:&Connection,scope:Scope,p:&Physical,s:&Stored)->Result<TxtCatalogLink>{
    if s.work!=p.work||s.hash!=p.space.resource_hash||s.len!=p.space.byte_len||s.requests[0]==s.requests[1]{
        return Err(Error::Integrity("TXT link coordinate or identity mismatch".into()));
    }
    let digests=fingerprints(scope,p,s.requests);
    let work=retry(conn,scope,s.origin,s.requests[0],&digests[0])?
        .ok_or_else(||Error::Integrity("TXT work receipt missing".into()))?;
    let edition=retry(conn,scope,s.origin,s.requests[1],&digests[1])?
        .ok_or_else(||Error::Integrity("TXT edition receipt missing".into()))?;
    if work.fact.event!=(CatalogEvent::Create{entity:entity(EntityKind::Work,p.work),parent:None,fields:work_fields(p)})||
        edition.fact.event!=(CatalogEvent::Create{entity:entity(EntityKind::Edition,p.space.edition),
            parent:Some(work.fact.id),fields:Fields::new()})||
        work.fact.id.seq.checked_add(1)!=Some(edition.fact.id.seq){
        return Err(Error::Integrity("TXT link creation mismatch".into()));
    }
    Ok(TxtCatalogLink{scope,space:p.space.clone(),work:p.work,work_creation:work.fact.id,edition_creation:edition.fact.id})
}

impl Db{
    pub(crate) fn publish_txt_catalog(&mut self,scope:Scope,space:&TextSpace,work_request:Uuid,edition_request:Uuid)->Result<TxtCatalogLink>{
        if work_request.is_nil()||edition_request.is_nil()||work_request==edition_request{
            return Err(Error::Invalid("TXT publication requires distinct request IDs".into()));
        }
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("TXT publication requires active scope".into()));
        }
        let origin=identity_uuid(&self.identity()?.origin_id)?;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let p=physical(&tx,space.edition)?;
        if p.space!=*space{return Err(Error::Invalid("stale TXT coordinate".into()));}
        let requests=[work_request,edition_request];
        if let Some(old)=stored(&tx,scope,space.edition)?{
            if old.requests!=requests||old.origin!=origin{return Err(Error::Invalid("TXT publication already bound to another request".into()));}
            return checked_link(&tx,scope,&p,&old);
        }
        let digests=fingerprints(scope,&p,requests);
        for (request,digest) in requests.iter().zip(&digests){
            if retry(&tx,scope,origin,*request,digest)?.is_some(){
                return Err(Error::Integrity("TXT publication receipt without link".into()));
            }
        }
        let (mut total,mut used)=usage(&tx)?;
        let last=local_prefix(&tx,scope,origin)?;
        let state=replay_mixed(scope,load_mixed(&tx,scope)?).map_err(|e|Error::Integrity(format!("mixed replay: {e}")))?;
        if !state.is_complete()||state.frontier().get(&origin).copied().unwrap_or(0)!=last{
            return Err(Error::Invalid("TXT publication requires complete accepted journal".into()));
        }
        let catalog=state.catalog().expect("complete");
        let work_key=entity(EntityKind::Work,p.work);let edition_key=entity(EntityKind::Edition,space.edition);
        if catalog.entities.contains_key(&work_key)||catalog.entities.contains_key(&edition_key){
            return Err(Error::Invalid("existing catalog identity requires explicit future attachment".into()));
        }
        let ops=state.into_complete_operations()
            .ok_or_else(||Error::Integrity("complete journal inventory unavailable".into()))?;
        let work_id=OpId{origin,seq:next_sequence(last)?};
        let edition_id=OpId{origin,seq:next_sequence(work_id.seq)?};
        let envelope=|id,event|MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
            fact:CatalogFact{scope,id,event},delivery:BTreeMap::new()});
        let new=[envelope(work_id,CatalogEvent::Create{entity:work_key,parent:None,fields:work_fields(&p)}),
            envelope(edition_id,CatalogEvent::Create{entity:edition_key,parent:Some(work_id),fields:Fields::new()})];
        let state=replay_mixed(scope,ops.into_values().chain(new.iter().cloned()))
            .map_err(|e|Error::Invalid(format!("TXT publication replay: {e}")))?;
        if !state.is_complete()||!state.accepted().contains_key(&edition_id){
            return Err(Error::Invalid("TXT publication not accepted".into()));
        }
        drop(state);
        for ((op,request),digest) in new.iter().zip(requests).zip(digests){
            let record=encode_mixed(op).map_err(|e|Error::Invalid(format!("TXT publication record: {e}")))?;
            check_room(total,used,record.len())?;
            insert_local(&tx,scope,op.id(),request,&record)?;
            let checksum=binding(scope,request,&digest,&record);
            tx.execute("INSERT INTO catalog_local_request VALUES (?1,?2,?3,?4,?5)",
                params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
                    request.as_bytes().as_slice(),digest.as_slice(),checksum.as_slice()])?;
            total+=1;used+=record.len();
        }
        tx.execute("INSERT INTO txt_catalog_link VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),
                space.edition.to_string(),p.work.to_string(),space.resource_hash.as_slice(),space.byte_len as i64,
                origin.as_bytes().as_slice(),work_request.as_bytes().as_slice(),edition_request.as_bytes().as_slice()])?;
        let read=stored(&tx,scope,space.edition)?.ok_or_else(||Error::Integrity("TXT link missing".into()))?;
        let result=checked_link(&tx,scope,&physical(&tx,space.edition)?,&read)?;
        if result.space!=*space||result.work_creation!=work_id||result.edition_creation!=edition_id{
            return Err(Error::Integrity("TXT publication changed before commit".into()));
        }
        tx.commit()?;Ok(result)
    }
    pub(crate) fn txt_catalog_link(&self,scope:Scope,edition:Uuid)->Result<Option<TxtCatalogLink>>{
        self.check_read_scope(scope)?;
        let Some(s)=stored(&self.conn,scope,edition)? else{
            verify_publication_pairs(&self.conn,Some((scope,edition)))?;
            return Ok(None)
        };
        let p=physical(&self.conn,edition)?;
        Ok(Some(checked_link(&self.conn,scope,&p,&s)?))
    }
    pub(crate) fn active_txt_link(&self,scope:Scope,edition:Uuid)->Result<TxtCatalogLink>{
        if !self.checked_scopes()?.iter().any(|s|s.active&&s.scope==scope){
            return Err(Error::Invalid("TXT read requires active scope".into()));
        }
        self.txt_catalog_link(scope,edition)?.ok_or_else(||Error::NotFound("TXT catalog link".into()))
    }
    pub(crate) fn visible_txt_state(&self,scope:Scope,edition:Uuid)->Result<(TxtCatalogLink,crate::mixed_journal::MixedReplay)>{
        let link=self.active_txt_link(scope,edition)?;
        let state=self.mixed_replay(scope)?;
        validate_visible(&link,&state)?;
        Ok((link,state))
    }
    pub(in crate::storage::sqlite) fn verify_txt_links(&self)->Result<()>{
        let mut stmt=self.conn.prepare("SELECT library,epoch,edition_id FROM txt_catalog_link LIMIT ?1")?;
        let mut rows=stmt.query([(MAX_JOURNAL_RECORDS+1) as i64])?;let mut seen=0;
        while let Some(row)=rows.next()?{
            seen+=1;if seen>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("TXT link capacity exceeded".into()));}
            let library:Vec<u8>=row.get(0)?;let epoch:Vec<u8>=row.get(1)?;let edition:String=row.get(2)?;
            let scope=Scope{library:parse_uuid(&library)?,epoch:parse_uuid(&epoch)?};
            let edition=identity_uuid(&edition)?;
            let s=stored(&self.conn,scope,edition)?.ok_or_else(||Error::Integrity("TXT link missing".into()))?;
            checked_link(&self.conn,scope,&physical(&self.conn,edition)?,&s)?;
        }
        verify_publication_pairs(&self.conn,None)
    }
}

fn validate_visible(link:&TxtCatalogLink,state:&crate::mixed_journal::MixedReplay)->Result<()>{
    let catalog=state.catalog().ok_or_else(||Error::Invalid("catalog is incomplete".into()))?;
    let work=catalog.entities.get(&entity(EntityKind::Work,link.work));
    let edition=catalog.entities.get(&entity(EntityKind::Edition,link.space.edition));
    if !work.is_some_and(|v|v.creation==link.work_creation&&v.visible_generation().is_some())||
        !edition.is_some_and(|v|v.creation==link.edition_creation&&v.parent==Some(entity(EntityKind::Work,link.work))&&v.visible_generation().is_some()){
        return Err(Error::Invalid("TXT edition is not visible".into()));
    }
    Ok(())
}

// The raw history API stays usable for unlinked E1 fixtures and evidence.
// A NEW run for a linked local edition cannot bypass the current catalog
// or exact coordinate guard. Old committed retries are handled earlier.
pub(super) fn guard_linked_start(conn:&Connection,scope:Scope,space:&TextSpace,
    state:&super::replay::JournalState)->Result<()>{
    let Some(s)=stored(conn,scope,space.edition)? else{
        // A missing attachment must not silently turn a published edition
        // back into an unrestricted legacy run.
        return verify_publication_pairs(conn,Some((scope,space.edition)))
    };
    let link=checked_link(conn,scope,&physical(conn,space.edition)?,&s)?;
    if link.space!=*space{return Err(Error::Invalid("run does not match linked TXT coordinate".into()));}
    let super::replay::JournalState::Mixed(state)=state else{
        return Err(Error::Integrity("TXT link lacks mixed journal".into()));
    };
    validate_visible(&link,state)
}

// Existing v13 publication fingerprints are reconstructible from the two
// consecutive creation receipts and the immutable physical coordinate.
// Never infer a link from coincident UUIDs alone. An ordinary Create or
// portable recovery uses different domain-separated fingerprints.
fn verify_publication_pairs(conn:&Connection,filter:Option<(Scope,Uuid)>)->Result<()>{
    let mut stmt=conn.prepare("SELECT a.library,a.epoch,a.origin,a.seq,a.record,a.digest,
        b.seq,b.record,b.digest,ra.request,rb.request,ca.command_digest,cb.command_digest
        FROM history_operation a JOIN history_operation b
            ON b.library=a.library AND b.epoch=a.epoch AND b.origin=a.origin AND b.seq=a.seq+1
        JOIN history_local_request ra ON ra.library=a.library AND ra.epoch=a.epoch AND ra.origin=a.origin AND ra.seq=a.seq
        JOIN history_local_request rb ON rb.library=b.library AND rb.epoch=b.epoch AND rb.origin=b.origin AND rb.seq=b.seq
        JOIN catalog_local_request ca ON ca.library=ra.library AND ca.epoch=ra.epoch AND ca.request=ra.request
        JOIN catalog_local_request cb ON cb.library=rb.library AND cb.epoch=rb.epoch AND cb.request=rb.request
        WHERE substr(a.record,1,4)=X'484C4331' AND substr(b.record,1,4)=X'484C4331'
          AND (?1 IS NULL OR (a.library=?1 AND a.epoch=?2)) LIMIT ?3")?;
    let library=filter.map(|(scope,_)|scope.library);let epoch=filter.map(|(scope,_)|scope.epoch);
    let mut rows=stmt.query(params![library.as_ref().map(|id|id.as_bytes().as_slice()),
        epoch.as_ref().map(|id|id.as_bytes().as_slice()),(MAX_JOURNAL_RECORDS+1) as i64])?;
    let mut seen=0;
    while let Some(row)=rows.next()?{
        seen+=1;
        if seen>MAX_JOURNAL_RECORDS{return Err(Error::Integrity("publication receipt capacity exceeded".into()));}
        let lib:Vec<u8>=row.get(0)?;let epoch:Vec<u8>=row.get(1)?;let origin:Vec<u8>=row.get(2)?;
        let scope=Scope{library:parse_uuid(&lib)?,epoch:parse_uuid(&epoch)?};
        let seq:i64=row.get(3)?;let record:Vec<u8>=row.get(4)?;let digest:Vec<u8>=row.get(5)?;
        let seq2:i64=row.get(6)?;let record2:Vec<u8>=row.get(7)?;let digest2:Vec<u8>=row.get(8)?;
        let MixedOperation::Catalog(a)=decoded_mixed(scope,&origin,seq,&record,&digest)? else{continue};
        let MixedOperation::Catalog(b)=decoded_mixed(scope,&origin,seq2,&record2,&digest2)? else{continue};
        let CatalogEvent::Create{entity:work,parent:None,..}=&a.fact.event else{continue};
        let CatalogEvent::Create{entity:edition,parent:Some(parent),..}=&b.fact.event else{continue};
        if work.kind!=EntityKind::Work||edition.kind!=EntityKind::Edition||*parent!=a.fact.id||
            filter.is_some_and(|(_,id)|id!=edition.id){continue;}
        let p=match physical(conn,edition.id){
            Ok(p)=>p,Err(Error::NotFound(_))=>continue,Err(e)=>return Err(e),
        };
        if p.work!=work.id{continue;}
        let req1:Vec<u8>=row.get(9)?;let req2:Vec<u8>=row.get(10)?;
        let requests=[parse_uuid(&req1)?,parse_uuid(&req2)?];
        let expected=fingerprints(scope,&p,requests);
        let fp1:Vec<u8>=row.get(11)?;let fp2:Vec<u8>=row.get(12)?;
        let match1=fp1.as_slice()==expected[0];let match2=fp2.as_slice()==expected[1];
        if !match1&&!match2{continue;}
        if !match1||!match2{return Err(Error::Integrity("partial TXT publication fingerprint".into()));}
        let s=stored(conn,scope,edition.id)?.ok_or_else(||Error::Integrity("TXT publication receipts missing link".into()))?;
        if s.requests!=requests||s.origin!=a.fact.id.origin{
            return Err(Error::Integrity("TXT publication link does not match receipt pair".into()));
        }
        checked_link(conn,scope,&p,&s)?;
    }
    Ok(())
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum SharedCommitBoundary { OperationInserted, ReceiptInserted, Committed }

#[cfg(test)]
mod shared_crash_tests;

// Both fresh publication and receipt lookup use the same checked active
// scope and identity within the immediate transaction.
fn shared_author(conn:&Connection,scope:Scope)->Result<(Uuid,Uuid)>{
    let (library,profile,origin):(String,String,String)=conn.query_row(
        "SELECT library_id,profile_id,origin_id FROM identity WHERE singleton=1",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let entries=super::scopes(conn)?;
    let mut active=entries.iter().filter(|s|s.active);
    if identity_uuid(&library)?!=scope.library||active.next().map(|s|s.scope)!=Some(scope)||active.next().is_some(){
        return Err(Error::Invalid("shared choice requires the active scope".into()));
    }
    Ok((identity_uuid(&origin)?,identity_uuid(&profile)?))
}

fn shared_receipt(conn:&Connection,command:&CatalogSharedChoice,origin:Uuid)->Result<Option<Operation>>{
    let scope=command.intent.context.scope;
    let args=[scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),command.request.as_bytes().as_slice()];
    let freeze:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM history_freeze WHERE library=?1 AND epoch=?2 AND request=?3)",args,|r|r.get(0))?;
    if freeze{return Err(Error::Invalid("request belongs to a draft freeze".into()));}
    let row=conn.query_row("SELECT o.origin,o.seq,o.record,o.digest
        FROM history_local_request r JOIN history_operation o USING(library,epoch,origin,seq)
        WHERE r.library=?1 AND r.epoch=?2 AND r.request=?3",args,
        |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,Vec<u8>>(3)?))).optional()?;
    let Some((old_origin,seq,record,digest))=row else{return Ok(None)};
    let MixedOperation::History(op)=decoded_mixed(scope,&old_origin,seq,&record,&digest)? else{
        return Err(Error::Invalid("request belongs to a catalog operation".into()));
    };
    if op.id.origin!=origin||op.event!=command.intent.event(){
        return Err(Error::Invalid("request reused with a different shared choice".into()));
    }
    Ok(Some(op))
}

impl Db{
    /// Historical receipt lookup; never grants permission to open or seek.
    pub(crate) fn shared_choice_receipt(&mut self,command:&CatalogSharedChoice)->Result<Option<Operation>>{
        command.validate()?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (origin,_)=shared_author(&tx,command.intent.context.scope)?;
        let result=shared_receipt(&tx,command,origin)?;
        tx.commit()?;Ok(result)
    }

    /// The bytes were read by the verified file executor. Hash and UTF-8
    /// coordinates are checked again by the reference projection under the
    /// same transaction as allocation and receipt publication.
    pub(crate) fn commit_shared_choice(&mut self,command:&CatalogSharedChoice,
        prepared:&TxtCatalogLink,text:&str)->Result<Operation>{
        self.commit_shared_choice_with(command,prepared,text,|_|Ok(()))
    }

    fn commit_shared_choice_with(&mut self,command:&CatalogSharedChoice,
        prepared:&TxtCatalogLink,text:&str,mut observe:impl FnMut(SharedCommitBoundary)->Result<()>)
        ->Result<Operation>{
        command.validate()?;
        let scope=command.intent.context.scope;
        self.draft_run_cache=None;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (origin,profile)=shared_author(&tx,scope)?;
        if let Some(op)=shared_receipt(&tx,command,origin)?{return Ok(op);}
        let physical=physical(&tx,command.edition)?;
        let stored=stored(&tx,scope,command.edition)?.ok_or_else(||Error::NotFound("TXT catalog link".into()))?;
        let link=checked_link(&tx,scope,&physical,&stored)?;
        if &link!=prepared{return Err(Error::Invalid("TXT link changed during shared choice".into()));}
        let (total,bytes)=usage(&tx)?;
        let last=local_prefix(&tx,scope,origin)?;
        let state=replay_mixed(scope,load_mixed(&tx,scope)?)
            .map_err(|e|Error::Integrity(format!("mixed replay: {e}")))?;
        validate_visible(&link,&state)?;
        if !state.is_complete()||state.frontier().get(&origin).copied().unwrap_or(0)!=last{
            return Err(Error::Invalid("shared choice requires complete local journal".into()));
        }
        if !matches!(state.accepted().get(&command.anchor),Some(MixedOperation::History(Operation{
            event:Event::RunStarted{profile:p,kind:RunKind::Initial,space,..},..})) if *p==profile&&*space==link.space){
            return Err(Error::Invalid("shared choice anchor does not match local edition/profile".into()));
        }
        let view=state.verified_initial(command.anchor,text.as_bytes())
            .map_err(|e|Error::Invalid(format!("shared history: {e}")))?;
        let intent=view.prepare_shared_choice(&command.intent.context,command.intent.selected)
            .map_err(|e|Error::Invalid(format!("shared choice: {e}")))?;
        // A draft on any participating edition, even on a reread run,
        // blocks a new choice. No draft is consumed or implicitly frozen.
        for id in &view.runs{
            let Some(MixedOperation::History(Operation{event:Event::RunStarted{space,..},..}))=state.accepted().get(id) else{
                return Err(Error::Integrity("missing shared run".into()));
            };
            if super::draft::read_draft(&tx,scope,space.edition)?.is_some(){
                return Err(Error::Invalid("shared choice requires freeze of unpublished draft".into()));
            }
        }
        let op=Operation{scope,id:OpId{origin,seq:next_sequence(last)?},schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event:intent.event()};
        let encoded=encode_operation(&op).map_err(|e|Error::Invalid(format!("shared choice record: {e}")))?;
        check_room(total,bytes,encoded.len())?;
        let ops=state.into_complete_operations().ok_or_else(||Error::Integrity("complete inventory missing".into()))?;
        let next=replay_mixed(scope,ops.into_values().chain([MixedOperation::History(op.clone())]))
            .map_err(|e|Error::Invalid(format!("shared choice replay: {e}")))?;
        if !next.is_complete()||!next.accepted().contains_key(&op.id){
            return Err(Error::Invalid("shared choice not accepted".into()));
        }
        super::local::insert_local_with(&tx,scope,op.id,command.request,&encoded,
            ||observe(SharedCommitBoundary::OperationInserted))?;
        observe(SharedCommitBoundary::ReceiptInserted)?;
        tx.commit()?;
        observe(SharedCommitBoundary::Committed)?;
        Ok(op)
    }
}
