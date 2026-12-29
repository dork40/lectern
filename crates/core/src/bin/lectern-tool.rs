//! Lectern's core without the window, for the tests that compare it with the Python version and for measuring.
//!
//!     lectern-tool scan [FOLDER]            scan the library in the usual places (after adding FOLDER)
//!     lectern-tool book PATH                what a scan would store for the book at PATH, as JSON
//!     lectern-tool find FOLDER              the books found below FOLDER, as JSON
//!     lectern-tool write PATH JSON          write details or a cover into a file: {fields, single, cover, mime}
//!     lectern-tool covers TITLE AUTHOR      covers found online (LECTERN_COVER_SERVER: a stand-in), as JSON
//!     lectern-tool best-cover TITLE AUTHOR  the one that would be taken without asking
//!     lectern-tool rewrite                  read everything in the library and store it again unchanged
//!     lectern-tool same-book                 lines of [stored row, book found there now]: is it another one?
//!     lectern-tool test-scan | test-open PATH   driven by tests/rust/rust_scanner.py
use lectern_core::consts::Dirs;
use lectern_core::db::{Database, Scanned};
use lectern_core::metadata::FileInfo;
use lectern_core::models::{Chapter, Track};
use lectern_core::pyjson::{dumps, loads};
use lectern_core::scanner::Scanner;
use serde_json::{Value, json};
use std::io::BufRead;
use std::sync::{Arc, Mutex};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn book_json(b: &Scanned) -> Value {
    json!({
        "path": b.path, "root": b.root, "kind": b.kind.as_str(), "title": b.title, "author": b.author,
        "narrator": b.narrator, "series": b.series, "series_index": b.series_index, "year": b.year,
        "duration": b.duration, "tracks": b.tracks.iter().map(Track::to_json).collect::<Vec<_>>(),
        "chapters": b.chapters.iter().map(Chapter::to_json).collect::<Vec<_>>(), "signature": b.signature,
        "fingerprint": b.fingerprint, "cover_path": b.cover_path, "cover_source": b.cover_source,
        "tagged": {"titles": b.tagged.titles, "author": b.tagged.author},
    })
}

/// What the Python tests pretend: {duration, mountinfo, broken, no_folder_ids, infos: {path: {...}}}
fn pretend(scanner: &mut Scanner, setup: &Value) -> Arc<Mutex<Vec<String>>> {
    let reads = Arc::new(Mutex::new(Vec::new()));
    if let Some(d) = setup["duration"].as_f64() {
        let setup = setup["infos"].clone();
        let reads = reads.clone();
        scanner.sys.read = Box::new(move |path| {
            reads.lock().expect("no panic elsewhere").push(path.to_string());
            let mut info = FileInfo { path: path.into(), duration: d, ..FileInfo::default() };
            if let Some(i) = setup.get(path) {
                info.duration = i["duration"].as_f64().unwrap_or(d);
                info.chapters = i["chapters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| Some((c[0].as_f64()?, c[1].as_str()?.to_string())))
                    .collect();
                for key in ["title", "album", "artist"] {
                    if let Some(v) = i["tags"][key].as_str() {
                        info.tags.insert(key, v.into());
                    }
                }
                info.cover = i["cover"].as_str().map(|c| (c.as_bytes().to_vec(), "image/jpeg".into()));
            }
            info
        });
    }
    if let Some(t) = setup["mountinfo"].as_str() {
        scanner.sys.drives.table = t.into();
    }
    scanner.sys.broken =
        setup["broken"].as_array().into_iter().flatten().filter_map(|b| Some(b.as_str()?.into())).collect();
    if setup["no_folder_ids"] == json!(true) {
        scanner.sys.folder_id = |_| json!([0, 0]);
    }
    reads
}

fn line() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().lock().read_line(&mut s)?;
    Ok(s.trim_end().into())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let dirs = Dirs::from_env();
    let mut scanner = Scanner::new(dirs.clone());
    match args[..] {
        ["scan", ref folder @ ..] => {
            dirs.create()?;
            let db = Database::open(&dirs.db())?;
            if let [folder] = folder {
                db.add_folder(folder)?;
                db.set_setting("cover_auto_fetch", &json!(false))?;
                db.set_setting("window_size", &json!([1100, 760]))?;
            }
            let t = std::time::Instant::now();
            let s = scanner.scan(&db, false, &|_, _| {});
            let out = json!({"seconds": t.elapsed().as_secs_f64(), "added": s.added.len(), "updated": s.updated,
                             "removed": s.removed, "errors": s.errors});
            println!("{}", dumps(&out));
        }
        ["book", path] => {
            let c = scanner.candidate_for(path, &[]).ok_or("no book there")?;
            println!("{}", dumps(&book_json(&scanner.build_book(&c))));
        }
        ["find", folder] => {
            let found = scanner.discover(folder, &mut vec![]);
            let found: Vec<Value> = found.iter().map(|c| book_json(&scanner.build_book(c))).collect();
            println!("{}", dumps(&Value::Array(found)));
        }
        ["write", path, change] => {
            let change = loads(change)?;
            let fields = change["fields"].as_object().into_iter().flatten();
            let fields: Vec<(&str, String)> =
                fields.map(|(k, v)| (k.as_str(), v.as_str().unwrap_or("").to_string())).collect();
            let cover = change["cover"].as_str().map(std::fs::read).transpose()?;
            let cover = cover.map(|d| (d, change["mime"].as_str().unwrap_or("image/jpeg").to_string()));
            let single = change["single"] == json!(true);
            lectern_core::tags::write(
                path,
                &lectern_core::tags::Change { fields: &fields, single, cover: cover.as_ref() },
            )?;
        }
        ["covers", title, author] => {
            let found = lectern_core::coversearch::search(title, author).map_err(|e| e.to_string())?;
            let list =
                found.iter().map(|f| json!([f.title, f.author, f.source.name(), f.thumb, f.full, f.square, f.score]));
            println!("{}", dumps(&Value::Array(list.collect())));
        }
        ["best-cover", title, author] => {
            let found = lectern_core::coversearch::best(title, author).map_err(|e| e.to_string())?;
            println!("{}", dumps(&found.map_or(Value::Null, |f| json!([f.title, f.source.name(), f.score]))));
        }
        #[cfg(unix)]
        ["pair", host, code, id, name] => {
            use lectern_core::cast::airplay::{PORT, Pairing, save};
            let paired = Pairing::begin(host, PORT)?.finish(code)?;
            save(&dirs.data.join("airplay-pairings.json"), id, name, &paired.auth_key)?;
        }
        #[cfg(unix)]
        ["owntone"] => {
            let o = lectern_core::cast::owntone::OwnTone::new(&dirs.data);
            o.start()?;
            o.stop();
        }
        ["same-book"] => {
            use lectern_core::samebook::{another_book, half_written, other_audio, other_title};
            for l in std::io::stdin().lock().lines() {
                let l = loads(&l?)?;
                let (old, new) = (l[0].as_object().ok_or("no row")?, &l[1]);
                let text = |k: &str| new[k].as_str().unwrap_or("").to_string();
                let tracks = new["tracks"].as_array().into_iter().flatten().filter_map(Track::from_json);
                let titles = new["tagged"]["titles"].as_array().into_iter().flatten();
                let new = Scanned {
                    path: text("path"),
                    root: text("root"),
                    kind: lectern_core::models::Kind::File,
                    title: text("title"),
                    author: text("author"),
                    narrator: String::new(),
                    series: String::new(),
                    series_index: String::new(),
                    year: String::new(),
                    duration: new["duration"].as_f64().unwrap_or(0.0),
                    tracks: tracks.collect(),
                    chapters: vec![],
                    signature: String::new(),
                    fingerprint: String::new(),
                    cover_path: None,
                    cover_source: None,
                    tagged: lectern_core::db::Tagged {
                        titles: titles.filter_map(|t| t.as_str().map(str::to_string)).collect(),
                        author: new["tagged"]["author"].as_str().unwrap_or("").into(),
                    },
                };
                let told = json!([
                    other_title(old, &new),
                    other_audio(old, &new),
                    another_book(old, &new),
                    half_written(old, &new)
                ]);
                println!("{}", dumps(&told));
            }
        }
        ["rewrite"] => {
            let db = Database::open(&dirs.db())?;
            for b in db.all_books()? {
                db.set_overrides(b.id, &b.overrides)?;
                db.set_audio(b.id, b.audio.as_ref())?;
                if let Some(r) = b.rate {
                    db.set_rate(b.id, r)?;
                }
            }
            db.checkpoint()?;
        }
        ["test-scan"] | ["test-open", _] => {
            let setup = loads(&line()?)?;
            if let Some(cache) = setup["cache"].as_str() {
                scanner = Scanner::new(Dirs { cache: cache.into(), ..dirs });
            }
            let reads = pretend(&mut scanner, &setup);
            let db = Database::open(setup["db"].as_str().ok_or("no database")?.as_ref())?;
            if let ["test-open", path] = args[..] {
                let id = scanner.open_book(&db, path)?;
                println!("{}", dumps(&json!([id, *reads.lock().expect("no panic elsewhere")])));
                return Ok(());
            }
            scanner.sys.event = Some(Box::new(|what, path| {
                println!("{}", dumps(&json!([what, path])));
                let _ = line();
            }));
            let s = scanner.scan(&db, setup["full"] == json!(true), &|_, _| {});
            let stats = json!({"added": s.added, "updated": s.updated, "removed": s.removed, "errors": s.errors});
            println!("{}", dumps(&json!(["done", stats, *reads.lock().expect("no panic elsewhere")])));
        }
        _ => return Err("lectern-tool scan [FOLDER] | book PATH | find FOLDER | rewrite".into()),
    }
    Ok(())
}
