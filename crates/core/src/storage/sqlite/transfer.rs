use super::{Db,catalog::{SELECT,book}};
use crate::{Book,Error,Result,transfer::SharedTxt};
use rusqlite::{Connection,OptionalExtension,params};

fn existing(conn:&Connection,edition:&str,bytes:i64,hash:&str)->Result<Option<Book>> {
    let found=conn.query_row(&format!("{SELECT} WHERE e.id=?1 OR e.asset_hash=?2"),
        params![edition,hash],book).optional()?;
    // Check both keys explicitly: two distinct rows may satisfy the OR.
    let count:i64=conn.query_row("SELECT count(*) FROM edition WHERE id=?1 OR asset_hash=?2",
        params![edition,hash],|r|r.get(0))?;
    if count>1 || found.as_ref().is_some_and(|b|b.edition_id!=edition||b.hash!=hash||b.bytes!=bytes) {
        return Err(Error::Invalid("physical TXT identity/hash collision".into()));
    }
    Ok(found)
}
impl Db {
    pub(crate) fn check_shared_txt(&self,item:&SharedTxt,hash:&str)->Result<()> {
        existing(&self.conn,&item.space.edition.to_string(),item.space.byte_len as i64,hash)?;
        Ok(())
    }
    pub(crate) fn attach_shared_txt(&mut self,item:&SharedTxt,hash:&str)->Result<Book> {
        self.attach_txt(item.space.edition,item.work,&item.title,item.space.byte_len as i64,hash,false)
    }
    pub(crate) fn manifest_txt_present(&self,id:uuid::Uuid,bytes:i64,hash:&str)->Result<bool>{
        let found=self.conn.query_row(&format!("{SELECT} WHERE e.id=?1"),[id.to_string()],book).optional()?;
        Ok(found.is_some_and(|b|b.hash==hash&&b.bytes==bytes))
    }
    pub(crate) fn attach_manifest_txt(&mut self,id:uuid::Uuid,work:uuid::Uuid,title:&str,bytes:i64,hash:&str)->Result<Book>{
        self.attach_txt(id,work,title,bytes,hash,true)
    }
    pub(crate) fn check_manifest_txt(&self,id:uuid::Uuid,bytes:i64,hash:&str)->Result<()>{
        existing(&self.conn,&id.to_string(),bytes,hash)?;Ok(())
    }
    fn attach_txt(&mut self,id:uuid::Uuid,work:uuid::Uuid,title:&str,bytes:i64,hash:&str,check_work:bool)->Result<Book>{
        let tx=self.conn.transaction()?;
        let work=work.to_string();let edition=id.to_string();
        if let Some(book)=existing(&tx,&edition,bytes,hash)?{return Ok(book);}
        let old:Option<String>=tx.query_row("SELECT title FROM work WHERE id=?1",[&work],|r|r.get(0)).optional()?;
        if check_work&&old.as_deref().is_some_and(|t|t!=title){return Err(Error::Invalid("physical TXT work collision".into()));}
        tx.execute("INSERT INTO asset(hash,bytes) VALUES(?1,?2)",params![hash,bytes])?;
        tx.execute("INSERT INTO work(id,title) VALUES(?1,?2) ON CONFLICT(id) DO NOTHING",params![work,title])?;
        tx.execute("INSERT INTO edition(id,work_id,asset_hash,format) VALUES(?1,?2,?3,'txt')",params![edition,work,hash])?;
        let result=tx.query_row(&format!("{SELECT} WHERE e.id=?1"),[edition],book)?;
        tx.commit()?;
        Ok(result)
    }
}
