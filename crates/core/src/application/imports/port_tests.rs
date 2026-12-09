use super::*;
use super::super::ports::StagedText;
use std::cell::RefCell;

struct FakeBlobs(RefCell<Vec<&'static str>>);
impl ImportBlobStore for FakeBlobs {
    fn stage_text(&self,_:&Path)->Result<StagedText>{
        self.0.borrow_mut().push("stage");
        Ok(StagedText{id:"stage".into(),hash:"hash".into(),bytes:5})
    }
    fn publish_text(&self,_:&str,_:&str,_:i64)->Result<()>{
        self.0.borrow_mut().push("publish");Ok(())
    }
    fn cleanup_text(&self,_:&str,_:&str,_:i64)->Result<()>{
        self.0.borrow_mut().push("cleanup");Ok(())
    }
}
struct FakeRepo { calls:RefCell<Vec<&'static str>>,fail:bool }
impl ImportRepository for FakeRepo {
    fn record(&self,_:&ImportIntent)->Result<()>{self.calls.borrow_mut().push("record");Ok(())}
    fn finish(&mut self,intent:&ImportIntent)->Result<Book>{
        self.calls.borrow_mut().push("finish");
        if self.fail{return Err(Error::Integrity("injected commit refusal".into()));}
        Ok(Book{edition_id:"edition".into(),title:intent.title.clone().unwrap(),hash:intent.hash.clone(),bytes:intent.bytes})
    }
    fn interrupt(&self,_:&str,_:&str)->Result<()>{self.calls.borrow_mut().push("interrupt");Ok(())}
    fn unfinished(&self,_:&str)->Result<ImportIntent>{unreachable!()}
}

#[test]
fn settlement_does_not_commit_on_failed_publication_and_retries_same_intent(){
    let files=ImportFiles{cas:FakeBlobs(RefCell::new(Vec::new()))};
    let mut repo=FakeRepo{calls:RefCell::new(Vec::new()),fail:true};
    let intent=files.stage(Path::new("book.txt")).unwrap();
    repo.record(&intent).unwrap();
    assert!(settle(&mut repo,&intent,Err(Error::Integrity("publish failed".into()))).is_err());
    assert_eq!(*repo.calls.borrow(),vec!["record","interrupt"]);
    assert!(settle(&mut repo,&intent,files.publish(&intent)).is_err());
    assert_eq!(*repo.calls.borrow(),vec!["record","interrupt","finish","interrupt"]);
    assert_eq!(*files.cas.0.borrow(),vec!["stage","publish"]);
    repo.fail=false;
    let book=settle(&mut repo,&intent,files.publish(&intent)).unwrap();
    assert_eq!(book.hash,intent.hash);
    files.cleanup(&intent);
    assert_eq!(*files.cas.0.borrow(),vec!["stage","publish","publish","cleanup"]);
}
