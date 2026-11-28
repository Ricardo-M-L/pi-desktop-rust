use crate::{
    browser_downloads::{Event, Handler},
    browser_store, storage,
};
use serde_json::{Value, json};
use std::{cell::RefCell, fs, path::PathBuf, rc::Rc};

#[test]
fn browser_addresses_bookmarks_and_profiles_preserve_shared_files() {
    assert_eq!(
        browser_store::address("localhost:8080/docs", None).unwrap(),
        "http://localhost:8080/docs"
    );
    assert_eq!(
        browser_store::address("example.org", None).unwrap(),
        "https://example.org/"
    );
    assert_eq!(
        browser_store::address("文档 a+b", Some("duckduckgo")).unwrap(),
        "https://duckduckgo.com/?q=%E6%96%87%E6%A1%A3%20a%2Bb"
    );
    for link in [
        "file:///tmp/project",
        "javascript:alert(1)",
        "about:config",
        "data:text/plain,abc",
    ] {
        assert!(!browser_store::allowed(link));
    }
    assert!(browser_store::allowed("about:blank"));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let original = json!([{"id":"existing","url":"https://example.org/","title":"Old","folder":"read","future":{"keep":true}}]);
    fs::write(root.join("browser-bookmarks.json"), original.to_string()).unwrap();
    let bookmarks =
        browser_store::put_bookmark(root, "https://example.org/", "Updated", "dev").unwrap();
    assert_eq!(bookmarks.len(), 1);
    assert_eq!(bookmarks[0]["future"], json!({"keep":true}));
    assert_eq!(bookmarks[0]["id"], "existing");
    assert_eq!(bookmarks[0]["folder"], "dev");
    let next = browser_store::put_bookmark(root, "https://example.net/", "Second", "").unwrap();
    assert_eq!(next.len(), 2);
    assert!(browser_store::put_bookmark(root, "file:///tmp/private", "Wrong", "").is_err());
    assert_eq!(
        browser_store::remove_bookmark(root, "existing")
            .unwrap()
            .len(),
        1
    );
    let html = root.join("bookmarks.html");
    fs::write(&html,r#"<DL><DT><H3>Dev &amp; Tools</H3><DL><DT><A HREF="https://example.net/">Duplicate</A><DT><A HREF='https://rust-lang.org/'>Rust</A><DT><A HREF="file:///local">Ignore</A></DL></DL>"#).unwrap();
    let imported = browser_store::import_bookmarks(root, &html).unwrap();
    assert_eq!(imported.len(), 2);
    let rust = &imported[1];
    assert_eq!(rust["folder"], "Dev & Tools");
    assert_eq!(
        browser_store::import_bookmarks(root, &html).unwrap().len(),
        2
    );
    let edited = browser_store::edit_bookmark(
        root,
        rust["id"].as_str().unwrap(),
        "Rust docs",
        "https://doc.rust-lang.org/",
        "Docs",
    )
    .unwrap();
    assert_eq!(edited[1]["title"], "Rust docs");
    assert_eq!(edited[1]["folder"], "Docs");
    let id = browser_store::identity(root).unwrap();
    assert_eq!(browser_store::identity(root).unwrap(), id);
    assert_ne!(
        browser_store::identity(&root.join("second-profile")).unwrap(),
        id
    );
    fs::write(root.join("browser-bookmarks.json"), "{").unwrap();
    assert!(browser_store::put_bookmark(root, "https://example.org/", "Other", "").is_err());
    assert_eq!(
        fs::read_to_string(root.join("browser-bookmarks.json")).unwrap(),
        "{"
    );
    assert!(
        storage::read_json::<Vec<Value>>(&root.join("missing"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn browser_downloads_publish_complete_files_without_overwriting_duplicate_names() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("report.txt"), b"original").unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let mut handler = Handler::at(dir.into(), move |e| seen.borrow_mut().push(e));
    let url = "http://localhost/report";
    let mut one = PathBuf::from("report.txt");
    let mut two = one.clone();
    assert!(handler.start(url.into(), &mut one));
    assert!(handler.start(url.into(), &mut two));
    assert_ne!(one, two);
    fs::write(&one, b"A").unwrap();
    fs::write(&two, b"B").unwrap();
    handler.finish(url.into(), None, true);
    assert!(!dir.join("report (1).txt").exists());
    handler.finish(url.into(), None, true);
    assert_eq!(fs::read(dir.join("report.txt")).unwrap(), b"original");
    assert_eq!(fs::read(dir.join("report (1).txt")).unwrap(), b"A");
    assert_eq!(fs::read(dir.join("report (2).txt")).unwrap(), b"B");
    let mut failed = PathBuf::from("failed.txt");
    assert!(handler.start(url.into(), &mut failed));
    fs::write(&failed, b"partial").unwrap();
    handler.finish(url.into(), Some(failed), false);
    assert!(!dir.join("failed.txt").exists());
    let rec = events.borrow();
    assert_eq!(
        rec.iter()
            .filter(|e| matches!(e, Event::End(_, Ok(_))))
            .count(),
        2
    );
    assert_eq!(
        rec.iter()
            .filter(|e| matches!(e, Event::End(_, Err(_))))
            .count(),
        1
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}
