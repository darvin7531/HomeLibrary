//! Resolve exact signed run coordinates against the current shared catalog.
use super::{Library,enrollment::ledger_error};
use crate::{Book,Error,Result,history::{OpId,Event,MAX_INTEGER},
    catalog::{EntityId,EntityKind,Field,Value},mixed_journal::{MixedOperation,decode_mixed},
    replication::EnrollmentAnchor,transfer::{SharedTxt,MAX_SHARED_TXT_BYTES,check_range}};
use uuid::Uuid;

impl Library {
    pub fn shared_txt(&self,anchor:EnrollmentAnchor,run:OpId)->Result<SharedTxt> {
        if run.origin.is_nil() || !(1..=MAX_INTEGER).contains(&run.seq) {
            return Err(Error::Invalid("invalid shared TXT run".into()));
        }
        let scope=anchor.scope();
        let ledger=self.enrollment_ledger(anchor)?;
        let page=ledger.signed_page(run.origin,run.seq-1,1).map_err(ledger_error)?;
        let proof=page.first().ok_or_else(||Error::NotFound("signed TXT declaration".into()))?;
        let decoded=decode_mixed(scope,&proof.record).map_err(|e|Error::Integrity(e.to_string()))?;
        if decoded.id()!=run{return Err(Error::NotFound("signed TXT declaration".into()));}
        let state=self.mixed_replay(scope)?;
        if state.accepted().get(&run)!=Some(&decoded){
            return Err(Error::Invalid("TXT declaration is not accepted".into()));
        }
        let MixedOperation::History(op)=decoded else{return Err(Error::Invalid("not a reading run".into()));};
        let Event::RunStarted{profile,space,..}=op.event else{return Err(Error::Invalid("not a reading run".into()));};
        if Uuid::parse_str(&self.identity()?.profile_id).ok()!=Some(profile) ||
            !(1..=MAX_SHARED_TXT_BYTES).contains(&space.byte_len){
            return Err(Error::Invalid("foreign profile or unsupported TXT size".into()));
        }
        let catalog=state.catalog().ok_or_else(||Error::Invalid("shared catalog incomplete".into()))?;
        let edition=catalog.entities.get(&EntityId{kind:EntityKind::Edition,id:space.edition})
            .filter(|e|e.visible_generation().is_some()).ok_or_else(||Error::NotFound("visible shared edition".into()))?;
        let work_key=edition.parent.filter(|p|p.kind==EntityKind::Work)
            .ok_or_else(||Error::Invalid("shared edition has no work".into()))?;
        let work=catalog.entities.get(&work_key).ok_or_else(||Error::NotFound("shared work".into()))?;
        let generation=work.visible_generation().and_then(|id|work.generations.get(&id))
            .ok_or_else(||Error::Invalid("shared work not visible".into()))?;
        let field=generation.fields.get(&Field::Title).ok_or_else(||Error::Invalid("missing shared title".into()))?;
        if field.alternatives.len()!=1 {return Err(Error::Invalid("shared title conflict".into()));}
        let Some(Value::Text(title))=field.alternatives.keys().next().and_then(|v|v.as_ref()) else{
            return Err(Error::Invalid("missing shared title".into()));
        };
        Ok(SharedTxt{run,space,work:work_key.id,title:title.clone()})
    }

    pub fn shared_txt_range(&self,anchor:EnrollmentAnchor,run:OpId,offset:u64,length:usize)->Result<Vec<u8>> {
        check_range(offset,length)?;
        let item=self.shared_txt(anchor,run)?;
        let end=offset.checked_add(length as u64).ok_or_else(||Error::Invalid("range overflow".into()))?;
        if end>item.space.byte_len{return Err(Error::Invalid("range outside signed TXT".into()));}
        let hash=hash_string(&item);
        let text=self.cas.read_text(&hash,item.space.byte_len as i64)?;
        Ok(text.as_bytes()[offset as usize..end as usize].to_vec())
    }

    /// Recheck current declaration at commit, verify whole file, publish
    /// immutable CAS object, then register physical book without authoring
    /// a new catalog identity or fabricating a local publication receipt.
    pub fn install_shared_txt(&mut self,anchor:EnrollmentAnchor,run:OpId,data:&[u8])->Result<Book> {
        let item=self.shared_txt(anchor,run)?;
        let hash=hash_string(&item);
        self.db.check_shared_txt(&item,&hash)?;
        self.cas.publish_download(&hash,item.space.byte_len as i64,data)?;
        self.db.attach_shared_txt(&item,&hash)
    }

    pub fn read_shared_txt(&self,anchor:EnrollmentAnchor,run:OpId)->Result<String> {
        let item=self.shared_txt(anchor,run)?;
        self.cas.read_text(&hash_string(&item),item.space.byte_len as i64)
    }
}
fn hash_string(item:&SharedTxt)->String {
    item.space.resource_hash.iter().map(|b|format!("{b:02x}")).collect()
}
