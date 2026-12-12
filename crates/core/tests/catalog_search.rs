use homelibrary_core::{Library, local_media::MediaMetadata};
use uuid::Uuid;

#[test]
fn search_scans_past_empty_pages_and_preserves_live_cursors() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::open(&dir.path().join("live")).unwrap();
    for title in ["A", "B", "КНИГА %_", "Я"] {
        let path = dir.path().join(format!("{title}.txt"));
        std::fs::write(&path, title).unwrap();
        lib.import_txt(path).unwrap();
    }
    let first = lib.search_txt_page("книга %_", None, 1).unwrap();
    assert!(first.books.is_empty());
    assert!(first.next_after.is_some());
    let mut after = first.next_after;
    let mut found = Vec::new();
    while let Some(cursor) = after {
        let page = lib.search_txt_page("книга %_", Some(&cursor), 1).unwrap();
        found.extend(page.books);
        after = page.next_after;
    }
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "КНИГА %_");
    assert!(lib.search_txt_page(" ", None, 1).is_err());
    assert!(lib.search_txt_page("a", None, 0).is_err());
    assert!(lib.search_txt_page(&"a".repeat(1025), None, 1).is_err());
}

#[test]
fn media_author_and_group_title_search_do_not_change_checkpoints() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = Library::open(&dir.path().join("live")).unwrap();
    assert!(lib.search_media_page("автор", Uuid::nil(), 1).unwrap().items.is_empty());
    let mut ids = Vec::new();
    for i in 0..3 {
        let path = dir.path().join(format!("part{i}.mp3"));
        std::fs::write(&path, format!("fixture {i}")).unwrap();
        ids.push(lib.import_local_media(&path).unwrap().id);
    }
    let metadata = lib.local_media_metadata(ids[1]).unwrap();
    lib.save_local_media_metadata(ids[1], MediaMetadata { author: "Иван Петров".into(), ..metadata }).unwrap();
    let checkpoint = lib.save_audio_checkpoint(ids[1], 500, 0).unwrap();
    let group = lib.create_audiobook("СБОРНИК".into(), ids.clone()).unwrap();
    let mut after = Uuid::nil();
    let mut found = Vec::new();
    loop {
        let page = lib.search_media_page("пЕТРОВ", after, 1).unwrap();
        found.extend(page.items);
        match page.next { Some(next) => after = next, None => break }
    }
    assert_eq!(found, vec![checkpoint]);
    assert_eq!(lib.search_audiobook_page("сборник", Uuid::nil(), 1).unwrap().items, vec![group]);
    assert!(lib.search_audiobook_page("сборник", Uuid::nil(), 0).is_err());
}
