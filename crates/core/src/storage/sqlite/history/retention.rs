//! Checked read-only inventory, no dependency pruning or retained-cap change.
use super::{read_records,usage,Db,MAX_JOURNAL_BYTES};
use crate::{Error,Result,catalog::{MAX_CATALOG_EDGES,MAX_CATALOG_VALUE_BYTES},
    history::{MAX_HISTORY_REQUIRED_EDGES,MAX_JOURNAL_RECORDS,MAX_JOURNAL_SCOPES,MAX_HISTORY_DRAFTS,MAX_HISTORY_PRODUCERS},
    mixed_journal::{RetentionInventory,RetentionUsage,RetainedScope,RetainedLocalRows,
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
                required_edges:0,required_edge_limit:MAX_HISTORY_REQUIRED_EDGES,semantic_edges:0,transport_edges:0,mixed_edge_limit:None,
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
                let origin=r.origins.entry(f.id.origin).or_default();
                origin.records+=1;origin.highest=f.id.seq;
                if origin.stored_prefix.checked_add(1)==Some(f.id.seq){origin.stored_prefix=f.id.seq;}
                digest.update(f.id.origin.as_bytes());digest.update(f.id.seq.to_be_bytes());
                digest.update((record.len() as u32).to_be_bytes());digest.update(Sha256::digest(&record));
                Ok(())
            })?;
            r.source_digest=digest.finalize().into();
            r.mixed_edge_limit=(r.catalog_records>0).then_some(MAX_MIXED_EDGES);
            r.required_edge_limit=r.mixed_edge_limit.unwrap_or(MAX_HISTORY_REQUIRED_EDGES);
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


impl Db{
    pub(crate) fn analyze_retention_cut(&self,cut:crate::mixed_journal::RetentionCut)
        ->Result<crate::mixed_journal::RetentionCutReport>{
        use crate::{history::{OpId,MAX_INTEGER},mixed_journal::{RetentionPin,analyze_retention_cut}};
        cut.validate()?;
        let stamp=self.read_stamp()?;
        let scope=cut.scope;
        self.check_read_scope(scope)?;
        let mut digest=Sha256::new();
        digest.update(b"HomeLibrary/retention-inventory/v1");
        digest.update(scope.library.as_bytes());digest.update(scope.epoch.as_bytes());
        let inventory=read_records(&self.conn,scope,|record,op|{
            let id=op.id();
            digest.update(id.origin.as_bytes());digest.update(id.seq.to_be_bytes());
            digest.update((record.len() as u32).to_be_bytes());digest.update(Sha256::digest(&record));
            Ok((id,(op,record.len())))
        })?.into_iter().collect::<BTreeMap<_,_>>();
        // Exact scope joins resolve request-based pins to their original
        // operation. LEFT JOIN intentionally refuses dangling bindings.
        let mut pins=BTreeMap::<OpId,std::collections::BTreeSet<RetentionPin>>::new();
        let queries=[
            (RetentionPin::Request,"SELECT origin,seq FROM history_local_request WHERE library=?1 AND epoch=?2 LIMIT ?3"),
            (RetentionPin::CatalogBinding,"SELECT r.origin,r.seq FROM catalog_local_request c LEFT JOIN history_local_request r USING(library,epoch,request) WHERE c.library=?1 AND c.epoch=?2 LIMIT ?3"),
            (RetentionPin::Freeze,"SELECT r.origin,r.seq FROM history_freeze f LEFT JOIN history_local_request r USING(library,epoch,request) WHERE f.library=?1 AND f.epoch=?2 LIMIT ?3"),
            (RetentionPin::Draft,"SELECT run_origin,run_seq FROM history_draft WHERE library=?1 AND epoch=?2 LIMIT ?3"),
            (RetentionPin::Producer,"SELECT run_origin,run_seq FROM history_producer WHERE library=?1 AND epoch=?2 LIMIT ?3"),
            (RetentionPin::TxtLink,"SELECT r.origin,r.seq FROM txt_catalog_link l LEFT JOIN history_local_request r ON r.library=l.library AND r.epoch=l.epoch AND r.request=l.work_request WHERE l.library=?1 AND l.epoch=?2 LIMIT ?3"),
            (RetentionPin::TxtLink,"SELECT r.origin,r.seq FROM txt_catalog_link l LEFT JOIN history_local_request r ON r.library=l.library AND r.epoch=l.epoch AND r.request=l.edition_request WHERE l.library=?1 AND l.epoch=?2 LIMIT ?3"),
        ];
        for (kind,sql) in queries{
            let mut stmt=self.conn.prepare(sql)?;
            let mut rows=stmt.query(params![scope.library.as_bytes().as_slice(),
                scope.epoch.as_bytes().as_slice(),(MAX_JOURNAL_RECORDS+1) as i64])?;
            let mut count=0;
            while let Some(row)=rows.next()?{
                count+=1;
                if count>MAX_JOURNAL_RECORDS{return Err(invalid("local pin capacity exceeded"));}
                let origin:Option<Vec<u8>>=row.get(0)?;
                let seq:Option<i64>=row.get(1)?;
                let (Some(origin),Some(seq))=(origin,seq) else{return Err(invalid("missing local pin target"));};
                let id=OpId{origin:super::parse_uuid(&origin)?,seq:seq as u64};
                if !(1..=MAX_INTEGER).contains(&id.seq)||!inventory.contains_key(&id){
                    return Err(invalid("missing local pin operation"));
                }
                if cut.contains(id){pins.entry(id).or_default().insert(kind);}
            }
        }
        let mut report=analyze_retention_cut(cut,digest.finalize().into(),inventory)
            .map_err(|e|invalid(&e.to_string()))?;
        report.pins=pins;
        if self.read_stamp()?!=stamp{return Err(invalid("source changed during cut scan; retry"));}
        Ok(report)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Library,Runtime,RuntimeConfig,history::*,mixed_journal::{RetentionCut,RetentionPin,CutEdges}};
    use uuid::Uuid;
    fn u(n:u128)->Uuid{Uuid::from_u128(n)}
    fn key(seq:u64)->OpId{OpId{origin:u(99),seq}}
    #[test]
    fn retained_inventory_distinguishes_stored_prefix_and_counts_edge_union(){
        let dir=tempfile::tempdir().unwrap();
        let mut lib=Library::open(dir.path()).unwrap();
        let empty=lib.retention_inventory().unwrap();
        assert_eq!(empty.records.used,0);assert_eq!(empty.scopes.used,0);
        let scope=lib.init_history().unwrap();
        let empty=lib.retention_inventory().unwrap();
        assert_eq!(empty.entries.len(),1);assert_eq!(empty.records.remaining(),MAX_JOURNAL_RECORDS);
        let op=|id,event,delivery|Operation{scope,id,schema:OP_SCHEMA,event,delivery};
        let run=encode_operation(&op(key(1),Event::RunStarted{
            profile:u(1),run:u(2),kind:RunKind::Initial,
            space:TextSpace{edition:u(3),resource_hash:[1;32],byte_len:100}},BTreeMap::new())).unwrap();
        let pos=encode_operation(&op(key(3),Event::PositionRecorded{run_start:key(1),session:u(4),
            byte_offset:10,kind:PositionKind::Active,supersedes:None},BTreeMap::from([(u(99),1)]))).unwrap();
        lib.mixed_store(scope,&[pos.clone(),run.clone()]).unwrap();
        let report=lib.retention_inventory().unwrap();let r=&report.entries[0];
        assert_eq!(report.records.used,2);assert_eq!(report.encoded_bytes.used,run.len()+pos.len());
        assert_eq!(r.history_records,2);assert_eq!(r.catalog_records,0);
        assert_eq!(r.required_edges,2);assert_eq!(r.semantic_edges,1);assert_eq!(r.transport_edges,2);
        assert_eq!(r.origins[&u(99)].stored_prefix,1);assert_eq!(r.origins[&u(99)].highest,3);
        assert_eq!(r.origins[&u(99)].missing_slots(),1);
        assert!(r.fits_replay_budget);assert_eq!(r.mixed_edge_limit,None);
        assert!(!lib.mixed_replay(scope).unwrap().is_complete());
        assert_ne!(r.source_digest,empty.entries[0].source_digest);
        lib.mixed_store(scope,&[run,pos]).unwrap();
        assert_eq!(lib.retention_inventory().unwrap(),report);
        let cut=RetentionCut{scope,through:BTreeMap::from([(u(99),3)])};
        let analyzed=lib.analyze_retention_cut(cut.clone()).unwrap();
        assert_eq!(analyzed.source_digest,r.source_digest);
        assert_eq!(analyzed.selected.len(),2);
        assert_eq!(analyzed.holes,BTreeMap::from([(u(99),1)]));
        assert_eq!(analyzed.missing[&key(2)],CutEdges{union:1,semantic:0,transport:1});
        assert_eq!(analyzed.cut_to_tail,analyzed.missing);
        assert_eq!(analyzed.selected_pending,std::collections::BTreeSet::from([key(3)]));
        assert_eq!(analyzed.stored_prefix[&u(99)],1);
        assert_eq!(analyzed.accepted_frontier[&u(99)],1);
        assert!(!analyzed.prefix_closed()&&!analyzed.selected_accepted());
        let huge=lib.analyze_retention_cut(RetentionCut{scope,through:BTreeMap::from([(u(99),MAX_INTEGER)])}).unwrap();
        assert_eq!(huge.holes[&u(99)],MAX_INTEGER-2);
        let closed=lib.analyze_retention_cut(RetentionCut{scope,through:BTreeMap::from([(u(99),1)])}).unwrap();
        assert!(closed.prefix_closed()&&closed.selected_accepted());
        assert!(!closed.source_complete);
        assert_eq!(closed.tail_to_cut[&key(1)],CutEdges{union:1,semantic:1,transport:1});
        assert!(!dir.path().join(".journal-index.sqlite").exists());
        drop(lib);
        let rt=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();
        assert_eq!(rt.handle().retention_inventory().unwrap().wait().unwrap(),report);
        assert_eq!(rt.handle().analyze_retention_cut(cut.clone()).unwrap().wait().unwrap(),analyzed);
        rt.shutdown().unwrap();
        let external=Connection::open(dir.path().join("library.db")).unwrap();
        external.execute("UPDATE history_operation SET digest=zeroblob(32) WHERE seq=3",[]).unwrap();
        drop(external);
        let lib=Library::open(dir.path()).unwrap();
        assert!(matches!(lib.retention_inventory(),Err(Error::Integrity(message)) if message.contains("journal record digest mismatch")));
        assert!(matches!(lib.analyze_retention_cut(cut),Err(Error::Integrity(message)) if message.contains("journal record digest mismatch")));
    }

    #[test]
    fn retained_inventory_accounts_archived_rows_and_local_obligations(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("live");
        let text="Hello, мир!";let source=dir.path().join("book.txt");
        std::fs::write(&source,text).unwrap();
        let mut lib=Library::open(&root).unwrap();let book=lib.import_txt(&source).unwrap();
        let scope=lib.init_history().unwrap();let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
            resource_hash:Sha256::digest(text.as_bytes()).into(),byte_len:book.bytes as u64};
        lib.publish_txt_catalog(scope,&space,u(1),u(2)).unwrap();
        let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial).unwrap();
        let p=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
            run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None})).unwrap();
        let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id).unwrap();
        let intent=view.prepare_shared_choice(&view.history.choice_context(),p.id).unwrap();
        lib.choose_catalog_shared_resume(&crate::mixed_journal::CatalogSharedChoice{
            request:u(7),edition:space.edition,anchor:anchor.id,intent}).unwrap();
        let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,
            run_start:anchor.id,session:u(6),expected_generation:0}).unwrap();
        let draft=lib.save_fenced_checkpoint(&lease,&DraftWrite{scope,edition:space.edition,
            run_start:anchor.id,session:u(6),byte_offset:9,expected_revision:0}).unwrap();
        let old=lib.retention_inventory().unwrap();let r=&old.entries[0];
        assert_eq!(r.records,5);assert_eq!(r.local.requests,5);assert_eq!(r.local.catalog_bindings,2);
        assert_eq!(r.local.txt_links,1);assert_eq!(r.local.drafts,1);assert_eq!(r.local.producers,1);
        assert_eq!(r.catalog_records,2);assert_eq!(r.history_records,3);assert_eq!(r.shared_decisions,1);
        assert_eq!(r.mixed_edge_limit,Some(MAX_MIXED_EDGES));
        let index=lib.rebuild_journal_index(scope).unwrap();
        assert_eq!(r.required_edges,index.required_edges);assert_eq!(r.metadata.used,index.value_bytes);
        assert_eq!(r.catalog_edges.used,index.catalog_edges);
        let backup=dir.path().join("backup");let restored=dir.path().join("restored");
        lib.backup(&backup).unwrap();Library::restore_backup(&backup,&restored).unwrap();
        let mut copy=Library::open(&restored).unwrap();let active=copy.init_history().unwrap();
        let report=copy.retention_inventory().unwrap();
        assert_eq!(report.records,old.records);assert_eq!(report.encoded_bytes,old.encoded_bytes);
        assert_eq!(report.scopes.used,2);
        let archived=report.entries.iter().find(|r|r.entry.scope==scope).unwrap();
        assert!(!archived.entry.active);assert_eq!(archived.source_digest,r.source_digest);
        assert_eq!(archived.local.requests,r.local.requests);assert_eq!(archived.local.drafts,r.local.drafts);
        assert_eq!(report.entries.iter().find(|r|r.entry.scope==active).unwrap().records,0);
        assert_eq!(report.records.remaining(),MAX_JOURNAL_RECORDS-5);
        assert_eq!(lib.retention_inventory().unwrap(),old);
        let cut=RetentionCut{scope,through:BTreeMap::from([(anchor.id.origin,p.id.seq)])};
        let local=lib.analyze_retention_cut(cut.clone()).unwrap();
        let historical=copy.analyze_retention_cut(cut).unwrap();
        assert_eq!(local,historical);
        assert!(local.prefix_closed()&&local.selected_accepted()&&local.source_complete);
        assert_eq!(local.selected.len(),4);
        for seq in 1..=2{
            let id=OpId{origin:anchor.id.origin,seq};
            assert_eq!(local.pins[&id],std::collections::BTreeSet::from(
                [RetentionPin::Request,RetentionPin::CatalogBinding,RetentionPin::TxtLink]));
        }
        assert_eq!(local.pins[&anchor.id],std::collections::BTreeSet::from(
            [RetentionPin::Request,RetentionPin::Draft,RetentionPin::Producer]));
        assert_eq!(local.tail_to_cut[&p.id],CutEdges{union:1,semantic:1,transport:1});
        let frozen=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(8),expected:draft,supersedes:Some(p.id)}).unwrap();
        let after=lib.analyze_retention_cut(RetentionCut{scope,through:BTreeMap::from([(anchor.id.origin,frozen.id.seq)])}).unwrap();
        assert_eq!(after.pins[&frozen.id],std::collections::BTreeSet::from([RetentionPin::Request,RetentionPin::Freeze]));
        assert!(!after.pins[&anchor.id].contains(&RetentionPin::Draft));
    }

    #[test]
    fn late_creation_collision_blocks_previously_closed_accepted_cut(){
        use crate::{catalog::{CatalogEvent,CatalogFact,EntityId,EntityKind,Field,Value},
            mixed_journal::{CatalogEnvelope,CATALOG_ENVELOPE_SCHEMA,encode_mixed}};
        let dir=tempfile::tempdir().unwrap();
        let mut lib=Library::open(dir.path()).unwrap();let scope=lib.init_history().unwrap();
        let entity=EntityId{kind:EntityKind::Work,id:u(50)};
        let create=|origin|encode_mixed(&crate::mixed_journal::MixedOperation::Catalog(CatalogEnvelope{
            schema:CATALOG_ENVELOPE_SCHEMA,delivery:BTreeMap::new(),fact:CatalogFact{
                scope,id:OpId{origin:u(origin),seq:1},event:CatalogEvent::Create{
                    entity,parent:None,fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])}}})).unwrap();
        let first=create(99);lib.mixed_store(scope,&[first]).unwrap();
        let cut=RetentionCut{scope,through:BTreeMap::from([(u(99),1)])};
        let initial=lib.analyze_retention_cut(cut.clone()).unwrap();
        assert!(initial.prefix_closed()&&initial.selected_accepted()&&initial.source_complete);
        lib.mixed_store(scope,&[create(100)]).unwrap();
        let after=lib.analyze_retention_cut(cut).unwrap();
        assert!(after.prefix_closed());assert!(!after.source_complete&&!after.selected_accepted());
        assert_eq!(after.selected_collision_blocked,std::collections::BTreeSet::from([key(1)]));
        assert_ne!(after.source_digest,initial.source_digest);
    }
}
