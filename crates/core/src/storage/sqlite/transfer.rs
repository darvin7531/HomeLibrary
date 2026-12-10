use super::{Db,catalog::{SELECT,book}};
use crate::{Book,Error,Result,transfer::SharedTxt};
use rusqlite::{Connection,OptionalExtension,params};

fn existing(conn:&Connection,item:&SharedTxt,hash:&str)->Result<Option<Book>> {
    let edition=item.space.edition.to_string();
    let found=conn.query_row(&format!("{SELECT} WHERE e.id=?1 OR e.asset_hash=?2"),
        params![edition,hash],book).optional()?;
    // Check both keys explicitly: two distinct rows may satisfy the OR.
    let count:i64=conn.query_row("SELECT count(*) FROM edition WHERE id=?1 OR asset_hash=?2",
        params![edition,hash],|r|r.get(0))?;
    if count>1 || found.as_ref().is_some_and(|b|b.edition_id!=edition||b.hash!=hash||b.bytes!=item.space.byte_len as i64) {
        return Err(Error::Invalid("physical TXT identity/hash collision".into()));
    }
    Ok(found)
}
impl Db {
    pub(crate) fn check_shared_txt(&self,item:&SharedTxt,hash:&str)->Result<()> {
        existing(&self.conn,item,hash)?;
        Ok(())
    }
    pub(crate) fn attach_shared_txt(&mut self,item:&SharedTxt,hash:&str)->Result<Book> {
        let tx=self.conn.transaction()?;
        if let Some(book)=existing(&tx,item,hash)?{return Ok(book);}
        let work=item.work.to_string();
        let edition=item.space.edition.to_string();
        tx.execute("INSERT INTO asset(hash,bytes) VALUES(?1,?2)",params![hash,item.space.byte_len as i64])?;
        tx.execute("INSERT INTO work(id,title) VALUES(?1,?2) ON CONFLICT(id) DO NOTHING",params![work,item.title])?;
        tx.execute("INSERT INTO edition(id,work_id,asset_hash,format) VALUES(?1,?2,?3,'txt')",params![edition,work,hash])?;
        let result=tx.query_row(&format!("{SELECT} WHERE e.id=?1"),[edition],book)?;
        tx.commit()?;
        Ok(result)
    }
}
