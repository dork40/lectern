//! The library, listening progress and settings in SQLite: the same file, tables and values as the Python
//! version, so either can go on where the other stopped.
//!
//! What this version doesn't know (tables, columns, settings, keys inside a value) is left as it is. A value
//! that can't be read is never written over without a copy.
use crate::models::{Book, Chapter, Kind, Track};
use crate::pyjson::{dumps, loads};
use rusqlite::types::{ToSql, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS books(
    id INTEGER PRIMARY KEY,
    path TEXT UNIQUE NOT NULL,
    root TEXT,
    kind TEXT NOT NULL,
    title TEXT, author TEXT, narrator TEXT, series TEXT, series_index TEXT, year TEXT,
    duration REAL DEFAULT 0,
    cover_path TEXT, cover_source TEXT,
    tracks TEXT, chapters TEXT,
    signature TEXT, fingerprint TEXT,
    added REAL,
    overrides TEXT DEFAULT '{}',
    audio TEXT
);
CREATE TABLE IF NOT EXISTS progress(
    book_id INTEGER PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    position REAL DEFAULT 0,
    last_played REAL DEFAULT 0,
    finished INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS bookmarks(
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    position REAL NOT NULL,
    note TEXT DEFAULT '',
    created REAL
);
CREATE TABLE IF NOT EXISTS listening(
    day TEXT NOT NULL,            -- local date, YYYY-MM-DD
    book_id INTEGER NOT NULL,     -- kept even if the book is removed later
    seconds REAL NOT NULL DEFAULT 0,
    PRIMARY KEY(day, book_id)
);
CREATE TABLE IF NOT EXISTS folders(path TEXT PRIMARY KEY);
";

pub const EDITABLE: [&str; 6] = ["title", "author", "narrator", "series", "series_index", "year"];
/// Covers chosen by the listener survive a scan.
pub const USER_COVER_SOURCES: [&str; 2] = ["online", "user"];
/// Root of books whose files are gone or whose library folder was removed. They are not shown; the scanner
/// gives them back with everything the listener left in them when the files turn up again.
pub const REMOVED_ROOT: &str = "(removed)";

/// Listened to, edited or set up in some way (b = books, p = progress).
const TOUCHED: &str = "(COALESCE(p.position, 0) != 0 OR COALESCE(p.last_played, 0) != 0 OR COALESCE(p.finished, 0) != 0 \
     OR COALESCE(b.overrides, '{}') != '{}' OR EXISTS(SELECT 1 FROM bookmarks m WHERE m.book_id = b.id))";

const SELECT: &str = "SELECT b.*, p.position, p.last_played, p.finished FROM books b \
     LEFT JOIN progress p ON p.book_id = b.id WHERE b.root IS NOT '(removed)'";

pub fn default_setting(key: &str) -> Value {
    match key {
        "skip_back" | "skip_forward" => json!(60),
        "fine_skip" => json!(15),
        "rewind_on_resume" | "sleep_fade" | "cover_auto_fetch" | "cover_auto_pick" | "background_playback" => {
            json!(true)
        }
        "rewind_after_minutes" | "rewind_seconds" => json!(10),
        "sleep_fade_seconds" | "sleep_rewind_seconds" => json!(30),
        "sleep_rewind_whole"
        | "sleep_screen_off"
        | "sleep_end_screen_off"
        | "cover_embed"
        | "onboarded"
        | "skip_silence"
        | "background_hint_shown"
        | "window_maximized" => json!(false),
        "sleep_last" => json!({"mode": "duration", "minutes": 30}),
        "audio_global" => json!({"boost": 1.0, "voice_clarity": false, "night_mode": false}),
        "view" => json!("grid"),
        "sort" => json!("recent"),
        "group" => json!("none"),
        "filter" => json!("all"),
        "rate" => json!(1.0),
        "theme" => json!("system"),
        "scan_version" => json!(0),
        "cover_misses" => json!({}),
        _ => Value::Null,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub id: i64,
    pub position: f64,
    pub note: String,
    pub created: f64,
}

/// What a scan finds out about a book.
#[derive(Debug, Clone, PartialEq)]
pub struct Scanned {
    pub path: String,
    pub root: String,
    pub kind: Kind,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    pub series_index: String,
    pub year: String,
    pub duration: f64,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub signature: String,
    pub fingerprint: String,
    pub cover_path: Option<String>,
    pub cover_source: Option<String>,
    pub tagged: Tagged,
}

/// What the files themselves say, to tell another book from the same one.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tagged {
    /// Title and album, or nothing if there is no title.
    pub titles: Vec<String>,
    pub author: String,
}

/// A book as it is in the file, column by column.
pub type StoredRow = Map<String, Value>;

/// The columns a scan fills; the rest of a row belongs to the listener.
pub(crate) const SCANNED: [&str; 14] = [
    "path",
    "root",
    "kind",
    "title",
    "author",
    "narrator",
    "series",
    "series_index",
    "year",
    "duration",
    "tracks",
    "chapters",
    "signature",
    "fingerprint",
];

/// Book id -> cover path and source.
pub type Covers = HashMap<i64, (Option<String>, Option<String>)>;

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Today's local date as YYYY-MM-DD.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn text(r: &Row, col: &str) -> Result<Option<String>> {
    Ok(match r.get_ref(col)? {
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Integer(i) => Some(i.to_string()),
        _ => None,
    })
}

fn number(r: &Row, col: &str) -> Result<Option<f64>> {
    Ok(match r.get_ref(col)? {
        ValueRef::Integer(i) => Some(i as f64),
        ValueRef::Real(f) => Some(f),
        _ => None,
    })
}

fn list<T>(text: Option<String>, item: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    let text = text.filter(|t| !t.is_empty()).unwrap_or_else(|| "[]".into());
    loads(&text).ok()?.as_array()?.iter().map(item).collect()
}

/// None if the row can't be read; it then stays out of the window and isn't written to.
fn row_to_book(r: &Row) -> Result<Option<Book>> {
    let id: i64 = r.get("id")?;
    let unreadable = |what: &str| {
        log::error!("book {id}: its {what} can't be read; leaving it alone");
        Ok(None)
    };
    let overrides = match loads(&text(r, "overrides")?.filter(|t| !t.is_empty()).unwrap_or_else(|| "{}".into())) {
        Ok(Value::Object(o)) => o,
        _ => return unreadable("details"),
    };
    let Some(tracks) = list(text(r, "tracks")?, Track::from_json) else { return unreadable("files") };
    let Some(chapters) = list(text(r, "chapters")?, Chapter::from_json) else { return unreadable("chapters") };
    let audio = match text(r, "audio")?.filter(|t| !t.is_empty()).map(|t| loads(&t)) {
        Some(Err(_)) => return unreadable("audio settings"),
        Some(Ok(v)) => Some(v),
        None => None,
    };
    let field = |k: &str| -> Result<String> {
        Ok(match overrides.get(k) {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => text(r, k)?.unwrap_or_default(),
        })
    };
    Ok(Some(Book {
        id,
        path: r.get("path")?,
        kind: if text(r, "kind")?.as_deref() == Some("folder") { Kind::Folder } else { Kind::File },
        title: field("title")?,
        author: field("author")?,
        narrator: field("narrator")?,
        series: field("series")?,
        series_index: field("series_index")?,
        year: field("year")?,
        duration: number(r, "duration")?.unwrap_or(0.0),
        cover_path: text(r, "cover_path")?,
        tracks,
        chapters,
        added: number(r, "added")?.unwrap_or(0.0),
        position: number(r, "position")?.unwrap_or(0.0),
        last_played: number(r, "last_played")?.unwrap_or(0.0),
        finished: number(r, "finished")?.unwrap_or(0.0) != 0.0,
        audio,
        rate: number(r, "rate")?,
        overrides,
    }))
}

pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    /// Opens the library, or makes a new one if there is no file. Fails without changing anything if the
    /// file isn't one.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA foreign_keys=ON")?;
        conn.execute_batch(SCHEMA)?;
        let has_rate = conn.prepare("SELECT * FROM books LIMIT 0")?.column_names().any(|c| c == "rate");
        if !has_rate {
            conn.execute_batch("ALTER TABLE books ADD COLUMN rate REAL")?;
        }
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn exec(&self, sql: &str, args: impl rusqlite::Params) -> Result<usize> {
        self.lock().prepare_cached(sql)?.execute(args)
    }

    fn rows<T>(&self, sql: &str, args: impl rusqlite::Params, map: impl FnMut(&Row) -> Result<T>) -> Result<Vec<T>> {
        self.lock().prepare_cached(sql)?.query_map(args, map)?.collect()
    }

    /// Push everything into the database file itself, so that a copy of it alone is complete.
    pub fn checkpoint(&self) -> Result<()> {
        self.lock().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }

    // -------------------------------------------------------------- settings
    /// The stored value; None if there is none; an error text if it can't be read.
    fn stored(conn: &Connection, key: &str) -> Result<Option<std::result::Result<Value, String>>> {
        let found = conn
            .prepare_cached("SELECT value FROM settings WHERE key=?")?
            .query_row([key], |r| text(r, "value"))
            .optional()?;
        Ok(found.map(|t| {
            let t = t.unwrap_or_default();
            loads(&t).map_err(|_| t)
        }))
    }

    pub fn setting(&self, key: &str) -> Value {
        match Self::stored(&self.lock(), key) {
            Ok(Some(Ok(v))) => v,
            Ok(None) => default_setting(key),
            Ok(Some(Err(_))) => {
                log::warn!("the setting {key} can't be read; using the default");
                default_setting(key)
            }
            Err(e) => {
                log::error!("cannot read the setting {key}: {e}");
                default_setting(key)
            }
        }
    }

    fn store(conn: &Connection, key: &str, value: &Value) -> Result<()> {
        let sql = "INSERT INTO settings(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value";
        if let Some(Err(old)) = Self::stored(conn, key)? {
            conn.prepare_cached(sql)?.execute(params![format!("unreadable:{key}"), dumps(&json!(old))])?;
        }
        conn.prepare_cached(sql)?.execute(params![key, dumps(value)])?;
        Ok(())
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::store(&tx, key, value)?;
        tx.commit()
    }

    /// Change single entries of a setting that is a dict, and may be changed by someone else too.
    pub fn update_setting(&self, key: &str, changes: Map<String, Value>, drop: &HashSet<String>) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let old = match Self::stored(&tx, key)? {
            Some(Ok(Value::Object(o))) => o,
            _ => Map::new(),
        };
        let mut new = old.clone();
        new.extend(changes);
        new.retain(|k, _| !drop.contains(k));
        if new != old {
            Self::store(&tx, key, &Value::Object(new))?;
        }
        tx.commit()
    }

    // --------------------------------------------------------------- folders
    pub fn folders(&self) -> Result<Vec<String>> {
        self.rows("SELECT path FROM folders ORDER BY path", [], |r| r.get(0))
    }

    pub fn add_folder(&self, path: &str) -> Result<()> {
        self.exec("INSERT OR IGNORE INTO folders(path) VALUES(?)", [path]).map(drop)
    }

    pub fn remove_folder(&self, path: &str) -> Result<()> {
        self.exec("DELETE FROM folders WHERE path=?", [path])?;
        self.hide_books(path).map(drop)
    }

    /// Take the books of `root` out of the library. Those with a place, bookmarks or anything else from the
    /// listener are kept out of sight. Returns how many books went.
    pub fn hide_books(&self, root: &str) -> Result<usize> {
        let ids: Vec<i64> = self.rows("SELECT id FROM books WHERE root=?", [root], |r| r.get(0))?;
        self.hide(&ids)?;
        Ok(ids.len())
    }

    /// The same for single books.
    pub fn hide(&self, ids: &[i64]) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        {
            let mut keep = tx.prepare(&format!(
                "UPDATE books SET root=? WHERE id IN (SELECT b.id FROM books b LEFT JOIN progress p ON p.book_id = b.id \
                 WHERE b.id=? AND ({TOUCHED} OR b.rate IS NOT NULL OR b.audio IS NOT NULL \
                 OR COALESCE(b.cover_source, '') = 'user' \
                 OR EXISTS(SELECT 1 FROM listening l WHERE l.book_id = b.id)))"
            ))?;
            let mut delete = tx.prepare("DELETE FROM books WHERE id=? AND root IS NOT ?")?;
            for id in ids {
                keep.execute(params![REMOVED_ROOT, id])?;
                delete.execute(params![id, REMOVED_ROOT])?;
            }
        }
        tx.commit()
    }

    /// Bring a hidden book back.
    pub fn show(&self, book_id: i64, root: &str) -> Result<()> {
        self.exec("UPDATE books SET root=? WHERE id=?", params![root, book_id]).map(drop)
    }

    // ----------------------------------------------------------------- books
    pub fn all_books(&self) -> Result<Vec<Book>> {
        Ok(self.rows(SELECT, [], row_to_book)?.into_iter().flatten().collect())
    }

    pub fn book(&self, id: i64) -> Result<Option<Book>> {
        Ok(self.rows(&format!("{SELECT} AND b.id=?"), [id], row_to_book)?.into_iter().flatten().next())
    }

    /// path -> (id, signature) of the books scanned from `root`.
    pub fn known_books(&self, root: &str) -> Result<HashMap<String, (i64, Option<String>)>> {
        let rows = self.rows("SELECT id, path, signature FROM books WHERE root=?", [root], |r| {
            Ok((r.get("path")?, (r.get("id")?, text(r, "signature")?)))
        })?;
        Ok(rows.into_iter().collect())
    }

    /// path -> audio files of the books scanned from `root`.
    pub fn files(&self, root: &str) -> Result<HashMap<String, Vec<String>>> {
        let rows = self.rows("SELECT path, tracks FROM books WHERE root=?", [root], |r| {
            let tracks = list(text(r, "tracks")?, |t| t.get("path")?.as_str().map(str::to_string));
            Ok((r.get("path")?, tracks.unwrap_or_default()))
        })?;
        Ok(rows.into_iter().collect())
    }

    /// id -> (cover path, source) of the books scanned from `root`.
    pub fn covers(&self, root: &str) -> Result<Covers> {
        let rows = self.rows("SELECT id, cover_path, cover_source FROM books WHERE root=?", [root], |r| {
            Ok((r.get("id")?, (text(r, "cover_path")?, text(r, "cover_source")?)))
        })?;
        Ok(rows.into_iter().collect())
    }

    /// Where the books in the library come from.
    pub fn roots(&self) -> Result<Vec<String>> {
        let rows =
            self.rows("SELECT DISTINCT root FROM books WHERE root IS NOT ?", [REMOVED_ROOT], |r| text(r, "root"))?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// Insert or update a scanned book. Returns its id. Everything from the listener stays.
    pub fn upsert_book(&self, d: &Scanned) -> Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let id = Self::upsert(&tx, d)?;
        tx.commit()?;
        Ok(id)
    }

    fn upsert(tx: &Connection, d: &Scanned) -> Result<i64> {
        let tracks = dumps(&Value::Array(d.tracks.iter().map(Track::to_json).collect()));
        let chapters = dumps(&Value::Array(d.chapters.iter().map(Chapter::to_json).collect()));
        let old: Option<(i64, Option<String>)> = tx
            .prepare_cached("SELECT id, cover_source FROM books WHERE path=?")?
            .query_row([&d.path], |r| Ok((r.get(0)?, text(r, "cover_source")?)))
            .optional()?;
        let kind = d.kind.as_str();
        let values: [&dyn ToSql; 13] = [
            &d.root,
            &kind,
            &d.title,
            &d.author,
            &d.narrator,
            &d.series,
            &d.series_index,
            &d.year,
            &d.duration,
            &d.signature,
            &d.fingerprint,
            &tracks,
            &chapters,
        ];
        let id = if let Some((id, source)) = old {
            tx.prepare_cached(
                "UPDATE books SET root=?, kind=?, title=?, author=?, narrator=?, series=?, series_index=?, year=?, \
                 duration=?, signature=?, fingerprint=?, tracks=?, chapters=? WHERE id=?",
            )?
            .execute(&[&values[..], &[&id]].concat()[..])?;
            let chosen = source.is_some_and(|s| USER_COVER_SOURCES.contains(&s.as_str()));
            if !chosen && d.cover_path.as_deref().is_some_and(|p| !p.is_empty()) {
                tx.prepare_cached("UPDATE books SET cover_path=?, cover_source=? WHERE id=?")?.execute(params![
                    d.cover_path,
                    d.cover_source,
                    id
                ])?;
            }
            id
        } else {
            let added = now();
            tx.prepare_cached(
                "INSERT INTO books(root, kind, title, author, narrator, series, series_index, year, duration, signature, \
                 fingerprint, tracks, chapters, path, cover_path, cover_source, added) \
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(&[&values[..], &[&d.path, &d.cover_path, &d.cover_source, &added]].concat()[..])?;
            tx.last_insert_rowid()
        };
        Ok(id)
    }

    /// fingerprint -> id -> path of the books nobody has listened to or edited yet.
    pub fn untouched(&self) -> Result<HashMap<String, BTreeMap<i64, String>>> {
        let rows = self.rows(
            &format!(
                "SELECT b.id, b.path, b.fingerprint FROM books b LEFT JOIN progress p ON p.book_id = b.id \
                 WHERE b.root IS NOT ? AND NOT {TOUCHED} ORDER BY b.id"
            ),
            [REMOVED_ROOT],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, text(r, "fingerprint")?)),
        )?;
        let mut out: HashMap<String, BTreeMap<i64, String>> = HashMap::new();
        for (id, path, fp) in rows {
            out.entry(fp.unwrap_or_default()).or_default().insert(id, path);
        }
        Ok(out)
    }

    /// (id, path, fingerprint) of all books, last listened to first.
    pub fn fingerprints(&self) -> Result<Vec<(i64, String, String)>> {
        self.rows(
            "SELECT b.id, b.path, b.fingerprint FROM books b LEFT JOIN progress p ON p.book_id = b.id \
             ORDER BY COALESCE(p.last_played, 0) DESC, b.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, text(r, "fingerprint")?.unwrap_or_default())),
        )
    }

    /// A book moved on disk: its old row takes over the new place, so everything that hangs on the id stays
    /// (progress, bookmarks, speed, edits, statistics, "last book").
    pub fn adopt(&self, old_id: i64, new_id: i64) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let source = |id: i64| -> Result<Option<(Option<String>, bool, bool)>> {
            tx.query_row("SELECT cover_source, rate IS NULL, audio IS NULL FROM books WHERE id=?", [id], |r| {
                Ok((text(r, "cover_source")?, r.get(1)?, r.get(2)?))
            })
            .optional()
        };
        let (Some((new_source, ..)), Some((old_source, no_rate, no_audio))) = (source(new_id)?, source(old_id)?)
        else {
            return Ok(());
        };
        let mut cols = SCANNED.to_vec();
        // the new row may be a copy that was set up already, though not listened to
        if no_rate {
            cols.push("rate");
        }
        if no_audio {
            cols.push("audio");
        }
        let (old_source, new_source) = (old_source.as_deref(), new_source.as_deref());
        if old_source != Some("user") && (old_source != Some("online") || new_source == Some("user")) {
            cols.extend(["cover_path", "cover_source"]);
        }
        let values: Vec<rusqlite::types::Value> =
            tx.query_row(&format!("SELECT {} FROM books WHERE id=?", cols.join(", ")), [new_id], |r| {
                (0..cols.len()).map(|i| r.get(i)).collect()
            })?;
        tx.execute("DELETE FROM books WHERE id=?", [new_id])?;
        let sets: Vec<String> = cols.iter().map(|c| format!("{c}=?")).collect();
        let args = values.into_iter().chain([old_id.into()]);
        tx.execute(&format!("UPDATE books SET {} WHERE id=?", sets.join(", ")), rusqlite::params_from_iter(args))?;
        tx.commit()
    }

    pub fn row(&self, book_id: i64) -> Result<Option<StoredRow>> {
        let rows = self.rows("SELECT * FROM books WHERE id=?", [book_id], |r| {
            let names = r.as_ref().column_names();
            let mut out = StoredRow::new();
            for (i, name) in names.into_iter().enumerate() {
                let value = match r.get_ref(i)? {
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                };
                out.insert(name.into(), value);
            }
            Ok(out)
        })?;
        Ok(rows.into_iter().next())
    }

    /// Another book was put in the place of one: `old` is its row from before, `new` the new book. The old one keeps
    /// its id and everything that hangs on it, out of sight, until its files turn up again and adopt() gives it their
    /// place. Returns the id of the new book.
    pub fn detach(&self, old: &StoredRow, new: &Scanned) -> Result<i64> {
        use rusqlite::types::Value as Sql;
        let value = |col: &str| match old.get(col) {
            Some(Value::String(s)) => Sql::Text(s.clone()),
            Some(Value::Number(n)) => n.as_i64().map(Sql::Integer).or(n.as_f64().map(Sql::Real)).unwrap_or(Sql::Null),
            _ => Sql::Null,
        };
        let id = value("id");
        let place = format!("{}::was {}", old.get("path").and_then(Value::as_str).unwrap_or(""), old["id"]);
        let mut args = vec![Sql::Text(place), Sql::Text(REMOVED_ROOT.into())];
        let cols: Vec<&str> = SCANNED[2..].iter().copied().chain(["cover_path", "cover_source"]).collect();
        args.extend(cols.iter().map(|c| value(c)));
        args.push(id);
        let sets: String = cols.iter().map(|c| format!(", {c}=?")).collect();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(&format!("UPDATE books SET path=?, root=?{sets} WHERE id=?"), rusqlite::params_from_iter(args))?;
        let new = Self::upsert(&tx, new)?;
        tx.commit()?;
        Ok(new)
    }

    pub fn set_cover(&self, book_id: i64, path: Option<&str>, source: Option<&str>) -> Result<()> {
        self.exec("UPDATE books SET cover_path=?, cover_source=? WHERE id=?", params![path, source, book_id])
            .map(drop)
    }

    pub fn cover_source(&self, book_id: i64) -> Result<Option<String>> {
        let rows = self.rows("SELECT cover_source FROM books WHERE id=?", [book_id], |r| text(r, "cover_source"))?;
        Ok(rows.into_iter().flatten().next())
    }

    /// Store edited details. `overrides` starts from the book's own, so keys this version doesn't know stay.
    pub fn set_overrides(&self, book_id: i64, overrides: &Map<String, Value>) -> Result<()> {
        let value = dumps(&Value::Object(overrides.clone()));
        self.exec("UPDATE books SET overrides=? WHERE id=?", params![value, book_id]).map(drop)
    }

    pub fn set_audio(&self, book_id: i64, audio: Option<&Value>) -> Result<()> {
        self.exec("UPDATE books SET audio=? WHERE id=?", params![audio.map(dumps), book_id]).map(drop)
    }

    pub fn set_rate(&self, book_id: i64, rate: f64) -> Result<()> {
        self.exec("UPDATE books SET rate=? WHERE id=?", params![rate, book_id]).map(drop)
    }

    // ------------------------------------------------------------- bookmarks
    pub fn bookmarks(&self, book_id: i64) -> Result<Vec<Bookmark>> {
        self.rows(
            "SELECT id, position, note, created FROM bookmarks WHERE book_id=? ORDER BY position",
            [book_id],
            |r| {
                Ok(Bookmark {
                    id: r.get("id")?,
                    position: number(r, "position")?.unwrap_or(0.0),
                    note: text(r, "note")?.unwrap_or_default(),
                    created: number(r, "created")?.unwrap_or(0.0),
                })
            },
        )
    }

    pub fn add_bookmark(&self, book_id: i64, position: f64, note: &str) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO bookmarks(book_id, position, note, created) VALUES(?, ?, ?, ?)",
            params![book_id, position, note, now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_bookmark(&self, id: i64, note: &str) -> Result<()> {
        self.exec("UPDATE bookmarks SET note=? WHERE id=?", params![note, id]).map(drop)
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<()> {
        self.exec("DELETE FROM bookmarks WHERE id=?", [id]).map(drop)
    }

    // ------------------------------------------------------------ statistics
    pub fn add_listening(&self, book_id: i64, seconds: f64, day: &str) -> Result<()> {
        self.exec(
            "INSERT INTO listening(day, book_id, seconds) VALUES(?, ?, ?) \
             ON CONFLICT(day, book_id) DO UPDATE SET seconds = seconds + excluded.seconds",
            params![day, book_id, seconds],
        )
        .map(drop)
    }

    pub fn listening_by_day(&self, since: &str) -> Result<HashMap<String, f64>> {
        let sql = "SELECT day, SUM(seconds) AS s FROM listening WHERE day >= ? GROUP BY day";
        Ok(self.rows(sql, [since], |r| Ok((r.get(0)?, number(r, "s")?.unwrap_or(0.0))))?.into_iter().collect())
    }

    /// Days with at least a minute.
    pub fn listening_days(&self) -> Result<Vec<String>> {
        self.rows("SELECT DISTINCT day FROM listening WHERE seconds >= 60 ORDER BY day", [], |r| r.get(0))
    }

    pub fn listening_total(&self) -> Result<f64> {
        let rows = self.rows("SELECT COALESCE(SUM(seconds), 0) AS s FROM listening", [], |r| number(r, "s"))?;
        Ok(rows.into_iter().flatten().next().unwrap_or(0.0))
    }

    pub fn listening_by_book(&self, limit: u32) -> Result<Vec<(i64, String, f64)>> {
        self.rows(
            "SELECT l.book_id, COALESCE(b.title, 'Removed book') AS title, SUM(l.seconds) AS s \
             FROM listening l LEFT JOIN books b ON b.id = l.book_id AND b.root IS NOT '(removed)' \
             GROUP BY l.book_id HAVING s >= 60 ORDER BY s DESC LIMIT ?",
            [limit],
            |r| Ok((r.get(0)?, r.get(1)?, number(r, "s")?.unwrap_or(0.0))),
        )
    }

    pub fn finished_count(&self) -> Result<i64> {
        self.lock().query_row(
            "SELECT COUNT(*) FROM progress p JOIN books b ON b.id = p.book_id WHERE p.finished=1 AND b.root IS NOT ?",
            [REMOVED_ROOT],
            |r| r.get(0),
        )
    }

    // -------------------------------------------------------------- progress
    pub fn last_played(&self, book_id: i64) -> Result<f64> {
        let rows =
            self.rows("SELECT last_played FROM progress WHERE book_id=?", [book_id], |r| number(r, "last_played"))?;
        Ok(rows.into_iter().flatten().next().unwrap_or(0.0))
    }

    /// `touch`: the book was really played, so it becomes the last one listened to.
    pub fn save_progress(&self, book_id: i64, position: f64, finished: Option<bool>, touch: bool) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.prepare_cached("INSERT OR IGNORE INTO progress(book_id) VALUES(?)")?.execute([book_id])?;
        tx.prepare_cached("UPDATE progress SET position=? WHERE book_id=?")?.execute(params![position, book_id])?;
        if touch {
            tx.prepare_cached("UPDATE progress SET last_played=? WHERE book_id=?")?
                .execute(params![now(), book_id])?;
        }
        if let Some(f) = finished {
            tx.prepare_cached("UPDATE progress SET finished=? WHERE book_id=?")?
                .execute(params![i64::from(f), book_id])?;
        }
        tx.commit()
    }
}
