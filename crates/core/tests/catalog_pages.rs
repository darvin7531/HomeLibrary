use homelibrary_core::{BookCursor, Error, Library, Runtime, RuntimeConfig, MAX_BOOK_PAGE};
use std::fs;
use tempfile::tempdir;

#[test]
fn pages_match_full_order_including_duplicate_and_unicode_titles() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();
    assert!(lib.list_page(None,1).unwrap().books.is_empty());
    assert!(lib.list_page(None,0).is_err());
    assert!(lib.list_page(None,MAX_BOOK_PAGE+1).is_err());
    for (i,title) in ["same","same","same","Альфа","Я","a","A","%_quoted'"].into_iter().enumerate() {
        let path=dir.path().join(format!("{title}.txt"));
        fs::write(&path,format!("unique body {i}")).unwrap();
        lib.import_txt(path).unwrap();
    }
    let expected=lib.list().unwrap();
    for size in [1,2,4,8,MAX_BOOK_PAGE] {
        let mut got=Vec::new();
        let mut after=None;
        loop {
            let page=lib.list_page(after.as_ref(),size).unwrap();
            assert!(page.books.len()<=size);
            got.extend(page.books);
            after=page.next_after;
            if after.is_none() { break; }
        }
        assert_eq!(got,expected);
    }
    let last=expected.last().unwrap();
    let cursor=BookCursor { title:last.title.clone(),edition_id:last.edition_id.clone() };
    let end=lib.list_page(Some(&cursor),1).unwrap();
    assert!(end.books.is_empty());
    assert!(end.next_after.is_none());
}

#[test]
fn live_cursor_does_not_shift_when_an_earlier_title_is_inserted() {
    let dir=tempdir().unwrap();
    let root=dir.path().join("live");
    let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();
    let h=rt.handle();
    for title in ["b","d","f"] {
        let source=dir.path().join(format!("{title}.txt"));
        fs::write(&source,title).unwrap();
        h.import_txt(source).unwrap().wait().unwrap();
    }
    let first=h.list_page(None,1).unwrap().wait().unwrap();
    assert_eq!(first.books[0].title,"b");
    let after=first.next_after.unwrap();
    for title in ["a","c"] {
        let source=dir.path().join(format!("{title}.txt"));
        fs::write(&source,title).unwrap();
        h.import_txt(source).unwrap().wait().unwrap();
    }
    let page=h.list_page(Some(after),MAX_BOOK_PAGE).unwrap().wait().unwrap();
    assert_eq!(page.books.iter().map(|b|b.title.as_str()).collect::<Vec<_>>(),vec!["c","d","f"]);
    assert!(page.next_after.is_none());
    assert_eq!(h.list().unwrap().wait().unwrap().len(),5);
    assert!(matches!(h.list_page(None,0).unwrap().wait(),Err(Error::Invalid(_))));
    rt.shutdown().unwrap();
}
