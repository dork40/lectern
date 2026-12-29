//! Nothing the listener has stored may get lost, whatever state the files are in.
use lectern_core::consts::write_atomic;
use lectern_core::db::{Database, REMOVED_ROOT, Scanned, Tagged};
use lectern_core::models::{Chapter, Kind, Track};
use serde_json::{Map, json};
use std::collections::HashSet;

fn scanned(path: &str) -> Scanned {
    Scanned {
        path: path.into(),
        root: "/lib".into(),
        kind: Kind::File,
        title: "Tides".into(),
        author: "Iris Bo".into(),
        narrator: String::new(),
        series: String::new(),
        series_index: String::new(),
        year: String::new(),
        duration: 100.0,
        tracks: vec![Track { path: path.into(), duration: 100.0, offset: 0.0, title: "Tides".into() }],
        chapters: vec![Chapter { title: "Tides".into(), start: 0.0, end: 100.0 }],
        signature: "s".into(),
        fingerprint: "f".into(),
        cover_path: None,
        cover_source: None,
        tagged: Tagged::default(),
    }
}

fn open(dir: &tempfile::TempDir) -> (Database, rusqlite::Connection) {
    let path = dir.path().join("library.db");
    (Database::open(&path).unwrap(), rusqlite::Connection::open(path).unwrap())
}

#[test]
fn a_file_that_is_no_library_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let junk = b"something else entirely, longer than a header of a database file would be. ".repeat(20);
    std::fs::write(&path, &junk).unwrap();
    assert!(Database::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), junk);
}

#[test]
fn an_unreadable_setting_is_kept_beside_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let (db, raw) = open(&dir);
    raw.execute("INSERT INTO settings VALUES('sleep_last', '{broken')", []).unwrap();
    assert_eq!(db.setting("sleep_last"), json!({"mode": "duration", "minutes": 30}));
    db.set_setting("sleep_last", &json!({"mode": "chapters"})).unwrap();
    assert_eq!(db.setting("unreadable:sleep_last"), json!("{broken"));
    assert_eq!(db.setting("sleep_last"), json!({"mode": "chapters"}));
}

#[test]
fn unreadable_books_stay_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let (db, raw) = open(&dir);
    let (a, b) = (db.upsert_book(&scanned("/lib/a.mp3")).unwrap(), db.upsert_book(&scanned("/lib/b.mp3")).unwrap());
    raw.execute("UPDATE books SET overrides='{oops' WHERE id=?", [a]).unwrap();
    let shown: Vec<i64> = db.all_books().unwrap().iter().map(|b| b.id).collect();
    assert_eq!(shown, [b]);
    let kept: String = raw.query_row("SELECT overrides FROM books WHERE id=?", [a], |r| r.get(0)).unwrap();
    assert_eq!(kept, "{oops");
}

#[test]
fn a_scan_keeps_everything_from_the_listener() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _raw) = open(&dir);
    let id = db.upsert_book(&scanned("/lib/a.mp3")).unwrap();
    db.save_progress(id, 42.5, Some(false), true).unwrap();
    db.set_rate(id, 1.35).unwrap();
    db.add_bookmark(id, 12.0, "here").unwrap();
    db.set_overrides(id, &Map::from_iter([("title".into(), json!("Mine")), ("rating".into(), json!(5))])).unwrap();
    assert_eq!(db.upsert_book(&Scanned { title: "New".into(), ..scanned("/lib/a.mp3") }).unwrap(), id);
    let b = db.book(id).unwrap().unwrap();
    assert_eq!(
        (b.title.as_str(), b.position, b.rate, b.overrides["rating"].clone()),
        ("Mine", 42.5, Some(1.35), json!(5))
    );
    db.remove_folder("/lib").unwrap();
    assert!(db.all_books().unwrap().is_empty());
    db.upsert_book(&scanned("/lib/a.mp3")).unwrap();
    assert_eq!(db.book(id).unwrap().unwrap().position, 42.5);
    assert_eq!(db.bookmarks(id).unwrap()[0].note, "here");
}

/// Another book was saved over an old one.
#[test]
fn the_old_book_steps_aside_whole_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let (db, raw) = open(&dir);
    let old = db.upsert_book(&scanned("/lib/a.mp3")).unwrap();
    db.save_progress(old, 42.5, None, true).unwrap();
    db.add_bookmark(old, 12.0, "here").unwrap();
    raw.execute("ALTER TABLE books ADD COLUMN later_version", []).unwrap();
    raw.execute("UPDATE books SET later_version=7", []).unwrap();
    let before = db.row(old).unwrap().unwrap();
    let new = Scanned { title: "Dunes".into(), duration: 7.0, ..scanned("/lib/a.mp3") };
    raw.execute_batch("CREATE TRIGGER full BEFORE INSERT ON books BEGIN SELECT RAISE(ABORT, 'disk full'); END")
        .unwrap();
    assert!(db.detach(&before, &new).is_err());
    assert_eq!(db.row(old).unwrap().unwrap(), before);
    raw.execute_batch("DROP TRIGGER full").unwrap();
    let id = db.detach(&before, &new).unwrap();
    assert_ne!(id, old);
    let b = db.book(id).unwrap().unwrap();
    assert_eq!((b.title.as_str(), b.position, db.bookmarks(id).unwrap().len()), ("Dunes", 0.0, 0));
    let mut kept = before;
    kept.insert("path".into(), json!(format!("/lib/a.mp3::was {old}")));
    kept.insert("root".into(), json!(REMOVED_ROOT));
    assert_eq!(db.row(old).unwrap().unwrap(), kept);
    assert_eq!(db.bookmarks(old).unwrap()[0].note, "here");
}

#[test]
fn single_entries_of_a_setting_change() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _raw) = open(&dir);
    db.set_setting("shrunk", &json!({"1": "a", "2": "b"})).unwrap();
    db.update_setting("shrunk", Map::from_iter([("3".into(), json!("c"))]), &HashSet::from(["1".to_string()]))
        .unwrap();
    assert_eq!(db.setting("shrunk"), json!({"2": "b", "3": "c"}));
}

#[test]
fn a_failed_write_leaves_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("albums.json");
    write_atomic(&path, b"old").unwrap();
    std::fs::create_dir(dir.path().join(format!("albums.json.{}.tmp", std::process::id()))).unwrap();
    assert!(write_atomic(&path, b"new").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
}
