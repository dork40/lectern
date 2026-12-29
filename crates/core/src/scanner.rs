//! Finds books on disk and keeps the library up to date with them.
//!
//! The rules are the Python version's. Its own tests for them run against this code too, see
//! tests/rust/rust_scanner.py.
use crate::consts::{AUDIO_EXTS, Dirs, write_atomic};
use crate::db::{Covers, Database, REMOVED_ROOT, SCANNED, Scanned, StoredRow, Tagged, USER_COVER_SOURCES};
use crate::drives::{Drives, folder_id, inside, realpath};
use crate::metadata::{self, FileInfo, Images};
use crate::models::{Book, Chapter, Kind, Track, folder_of};
use crate::pyjson::{dumps, loads};
use crate::samebook::{another_book, field, half_written, other_audio, other_title};
use crate::text::{casefold, digit, dirname, join, natural_key, splitext, stem, strip};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

static DISC_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:cd|dis[ck]|part|vol(?:ume)?)\s*[-_.]?\s*\d+\b.*$").expect("a valid pattern")
});
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    let words = "part|pt|chapter|chap|ch|track|disc|cd|side";
    Regex::new(&format!(r"(?i)^\s*(?:\d{{1,4}}\b|\d{{1,4}}[-_.)]|(?:{words})\s*[-_.]?\s*\d+)"))
        .expect("a valid pattern")
});

/// Root of books opened from a file manager, outside the library folders.
pub const OPENED_ROOT: &str = "";
/// Setting: path -> drive of these books.
const OPENED_FROM: &str = "opened_from";
/// Setting: book id -> fingerprint from before some of its files went.
const SHRUNK: &str = "shrunk";
/// Setting: book id -> [last played, its row] from before its files were half replaced.
const HALF_WRITTEN: &str = "half_written";

const THREADS: usize = 4;

/// Told what is happening and in which folder.
type Event = Box<dyn Fn(&str, &str) + Send + Sync>;

/// What the scanner asks the computer for. The tests change parts of it.
pub struct System {
    pub drives: Drives,
    pub read: Box<dyn Fn(&str) -> FileInfo + Send + Sync>,
    /// Folders that answer with an error.
    pub broken: Vec<String>,
    pub folder_id: fn(&str) -> Value,
    /// Told before a library folder is searched, before each folder in it, and afterwards.
    pub event: Option<Event>,
}

impl Default for System {
    fn default() -> Self {
        Self {
            drives: Drives::default(),
            read: Box::new(metadata::read_file),
            broken: vec![],
            folder_id,
            event: None,
        }
    }
}

impl System {
    fn list(&self, folder: &str) -> std::io::Result<std::fs::ReadDir> {
        if self.broken.iter().any(|b| b == folder) {
            return Err(std::io::Error::other("Input/output error"));
        }
        std::fs::read_dir(folder)
    }

    fn tell(&self, what: &str, path: &str) {
        if let Some(event) = &self.event {
            event(what, path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub path: String,
    pub kind: Kind,
    pub files: Vec<String>,
    pub root: String,
    /// The folder holds only this book.
    pub exclusive: bool,
    pub chapters_file: Option<String>,
    images: Arc<Images>,
}

impl Candidate {
    /// Changes when anything the book is built from does.
    pub fn signature(&self) -> String {
        let mut h = Sha1::new();
        for f in self.files.iter().chain(&self.chapters_file) {
            if let Ok(m) = std::fs::metadata(f) {
                h.update(format!("{f}|{}|{}\n", m.len(), mtime(&m)));
            }
        }
        hex(&h.finalize())
    }

    pub fn local_cover(&self) -> Option<String> {
        let name = (self.kind == Kind::File).then(|| stem(&self.path));
        metadata::find_local_cover(name, self.exclusive, &self.images)
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn since_epoch(m: &Metadata) -> (i64, u32) {
    match m.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => (d.as_secs() as i64, d.subsec_nanos()),
        Ok(Err(e)) if e.duration().subsec_nanos() == 0 => (-(e.duration().as_secs() as i64), 0),
        Ok(Err(e)) => (-(e.duration().as_secs() as i64) - 1, 1_000_000_000 - e.duration().subsec_nanos()),
        Err(_) => (0, 0),
    }
}

/// Whole seconds, rounded as Python's int(st_mtime) does it: the fraction goes through a float.
fn mtime(m: &Metadata) -> i64 {
    let (s, ns) = since_epoch(m);
    (s as f64 + 1e-9 * f64::from(ns)) as i64
}

/// Identity that survives renames and moves: the sizes of the audio files.
pub fn fingerprint(files: &[String]) -> String {
    let sizes: Vec<String> =
        files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len().to_string()).collect();
    hex(&Sha1::digest(sizes.join(",")))
}

fn audio_in(names: &[String]) -> Vec<String> {
    let audio = |n: &&String| AUDIO_EXTS.contains(&splitext(n).1.to_lowercase().as_str()) && !n.starts_with('.');
    let mut out: Vec<String> = names.iter().filter(audio).cloned().collect();
    out.sort_by_cached_key(|n| natural_key(n));
    out
}

fn standalone(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".m4b") || p.ends_with(".m4a")
}

/// The file names look like the numbered parts of one book.
fn looks_like_parts(paths: &[String]) -> bool {
    let stems: Vec<&str> = paths.iter().map(|p| stem(p)).collect();
    if stems.iter().all(|s| NUMBERED.is_match(s)) {
        return true;
    }
    // "Dune 01", "Dune 02" or "Dune - Part 1", "Dune - Part 2"
    let folded: Vec<Vec<char>> = stems.iter().map(|s| casefold(s).chars().collect()).collect();
    let (Some(a), Some(b)) = (folded.iter().min(), folded.iter().max()) else { return false };
    let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let prefix: String = a[..n].iter().collect();
    prefix.trim_matches([' ', '-', '_', '.']).chars().count() >= 3
        && stems.iter().all(|s| s.chars().skip(n).any(|c| digit(c).is_some()))
}

/// Path, modification time in ns and size: the same as long as nobody touches the file.
type FileKey = (String, i64, u64);

fn file_key(path: &str) -> Option<FileKey> {
    let m = std::fs::metadata(path).ok()?;
    let (s, ns) = since_epoch(&m);
    Some((path.into(), s * 1_000_000_000 + i64::from(ns), m.len()))
}

/// Album tags of loose files. Kept between runs, so an unchanged library can be grouped without opening files.
#[derive(Default)]
struct Albums {
    known: Mutex<HashMap<FileKey, String>>,
    /// Files read while grouping; used once more when their book is built.
    infos: Mutex<HashMap<FileKey, FileInfo>>,
    changed: std::sync::atomic::AtomicBool,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Albums {
    fn load(&self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let row = |r: &Value| {
            Some(((r.get(0)?.as_str()?.into(), r.get(1)?.as_i64()?, r.get(2)?.as_u64()?), r.get(3)?.as_str()?.into()))
        };
        let rows: Option<Vec<(FileKey, String)>> =
            loads(&text).ok().and_then(|v| v.as_array()?.iter().map(row).collect());
        match rows {
            Some(rows) => {
                let mut known = locked(&self.known);
                for (k, a) in rows {
                    known.entry(k).or_insert(a);
                }
            }
            // only a cache, but nothing that can't be read is written over
            None => drop(std::fs::rename(path, path.with_extension("json.unreadable"))),
        }
    }

    fn save(&self, path: &Path, keep: &HashSet<String>) {
        if !self.changed.load(Ordering::Relaxed) {
            return;
        }
        let known = locked(&self.known);
        let mut rows: Vec<_> = known.iter().filter(|(k, _)| keep.contains(&k.0)).collect();
        rows.sort();
        let rows = rows.into_iter().map(|((p, m, s), a)| json!([p, m, s, a])).collect();
        match write_atomic(path, dumps(&Value::Array(rows)).as_bytes()) {
            Ok(()) => self.changed.store(false, Ordering::Relaxed),
            Err(e) => log::warn!("cannot save the album cache: {e}"),
        }
    }

    fn album(&self, sys: &System, path: &str) -> String {
        let Some(key) = file_key(path) else { return String::new() };
        if let Some(a) = locked(&self.known).get(&key) {
            return a.clone();
        }
        let info = (sys.read)(path);
        let album = casefold(strip(info.tags.get("album").map_or("", String::as_str)));
        locked(&self.infos).insert(key.clone(), info);
        locked(&self.known).insert(key, album.clone());
        self.changed.store(true, Ordering::Relaxed);
        album
    }

    fn info(&self, sys: &System, path: &str) -> FileInfo {
        let ready = file_key(path).and_then(|k| locked(&self.infos).remove(&k));
        ready.unwrap_or_else(|| (sys.read)(path))
    }
}

/// Do something with every item on a few threads and return the results in order.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 {
        return items.iter().map(work).collect();
    }
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(items.len())));
    std::thread::scope(|s| {
        for _ in 0..THREADS.min(items.len()) {
            s.spawn(|| {
                while let Some((i, item)) =
                    Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?)))
                {
                    let result = work(item);
                    locked(&done).push((i, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// Names in a folder; those that aren't valid text can't be stored and are left out with a warning.
struct Listing {
    dirs: Vec<(String, bool)>,
    files: Vec<String>,
}

fn listing(sys: &System, folder: &str) -> std::io::Result<Listing> {
    let mut out = Listing { dirs: vec![], files: vec![] };
    for e in sys.list(folder)? {
        let e = e?;
        let Ok(name) = e.file_name().into_string() else {
            log::warn!("a name in {folder} isn't valid text; leaving it out");
            continue;
        };
        let kind = e.file_type()?;
        if kind.is_dir() || (kind.is_symlink() && e.path().is_dir()) {
            out.dirs.push((name, kind.is_symlink()));
        } else {
            out.files.push(name);
        }
    }
    Ok(out)
}

pub struct Scanner {
    pub sys: System,
    albums: Albums,
    dirs: Dirs,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Stats {
    pub added: Vec<i64>,
    pub updated: usize,
    pub removed: usize,
    pub errors: usize,
}

/// id -> path of books that are no longer where they were.
type Gone = HashMap<i64, String>;

/// Files by path and fingerprints by id, from before a folder was read.
type Before = (HashMap<String, Vec<String>>, HashMap<i64, String>);

struct Run<'a> {
    db: &'a Database,
    full: bool,
    progress: &'a (dyn Fn(usize, usize) + Sync),
    stats: Stats,
    seen: HashSet<String>,
    folder_ids: Map<String, Value>,
    mounts: BTreeSet<String>,
    /// Other audio in the place of a known book: its row from before, and what is there now.
    changed: HashMap<i64, (StoredRow, Scanned)>,
}

impl Scanner {
    pub fn new(dirs: Dirs) -> Self {
        Self { sys: System::default(), albums: Albums::default(), dirs }
    }

    /// Split the audio files of one folder into books:
    /// m4b and m4a files are books of their own; numbered names are the parts of one book; otherwise files with
    /// the same album are one book; anything else is a book in one file.
    fn group_files(&self, files: &[String]) -> Vec<Vec<String>> {
        let (single, rest): (Vec<String>, Vec<String>) = files.iter().cloned().partition(|f| standalone(f));
        let mut books: Vec<Vec<String>> = single.into_iter().map(|f| vec![f]).collect();
        if rest.is_empty() {
            return books;
        }
        if rest.len() == 1 || looks_like_parts(&rest) {
            books.push(rest);
            return books;
        }
        let albums = parallel(&rest, |f| self.albums.album(&self.sys, f));
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for (album, f) in albums.into_iter().zip(rest) {
            match groups.iter_mut().find(|(a, _)| *a == album) {
                Some((_, g)) => g.push(f),
                None => groups.push((album, vec![f])),
            }
        }
        for (album, group) in groups {
            if !album.is_empty() && group.len() > 1 {
                books.push(group);
            } else {
                books.extend(group.into_iter().map(|f| vec![f]));
            }
        }
        books
    }

    /// Every book below `root`. Folders that are there but can't be read are added to `unreadable`.
    pub fn discover(&self, root: &str, unreadable: &mut Vec<String>) -> Vec<Candidate> {
        let (mut out, mut todo) = (Vec::new(), vec![root.to_string()]);
        while let Some(folder) = todo.pop() {
            self.sys.tell("dir", &folder);
            let mut found = match listing(&self.sys, &folder) {
                Ok(l) => l,
                Err(e) => {
                    let gone = matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory);
                    if !gone {
                        log::warn!("cannot read {folder}: {e}");
                        unreadable.push(folder);
                    }
                    continue;
                }
            };
            found.dirs.retain(|(d, _)| !d.starts_with('.'));
            found.dirs.sort_by_cached_key(|(d, _)| natural_key(d));
            self.books_of(root, &folder, &mut found, &mut out);
            // links to folders are not followed, but may hold a disc of a book
            todo.extend(found.dirs.iter().rev().filter(|(_, link)| !link).map(|(d, _)| join(&folder, d)));
        }
        out
    }

    fn books_of(&self, root: &str, folder: &str, found: &mut Listing, out: &mut Vec<Candidate>) {
        // CD1, Disc 2 and so on belong to the book of the folder they are in
        let (mut disc_files, mut names) = (Vec::new(), HashMap::from([(folder.to_string(), found.files.clone())]));
        found.dirs.retain(|(d, _)| {
            if !DISC_DIR.is_match(d) {
                return true;
            }
            let sub = join(folder, d);
            let Ok(l) = listing(&self.sys, &sub) else { return true };
            let audio = audio_in(&l.files);
            if audio.is_empty() {
                return true;
            }
            disc_files.extend(audio.iter().map(|n| join(&sub, n)));
            names.insert(sub, l.files);
            false
        });
        let files: Vec<String> = audio_in(&found.files).iter().map(|n| join(folder, n)).collect();
        if files.is_empty() && disc_files.is_empty() {
            return;
        }
        let mut groups = self.group_files(&files);
        if !disc_files.is_empty() {
            match groups.iter_mut().find(|g| g.len() > 1 || !standalone(&g[0])) {
                Some(g) => g.extend(disc_files),
                None => groups.push(disc_files),
            }
        }
        let is_root = folder.trim_end_matches('/') == root.trim_end_matches('/');
        let alone = groups.len() == 1 && !is_root;
        let mut images: HashMap<String, Arc<Images>> = HashMap::new();
        let mut images_of = |dir: &str| {
            let list = || Arc::new(metadata::images_in(dir, names.get(dir).map_or(&[][..], Vec::as_slice)));
            images.entry(dir.to_string()).or_insert_with(list).clone()
        };
        let mut first_folder_book = true;
        for g in groups {
            if g.len() == 1 {
                let exclusive = alone && found.dirs.is_empty();
                // the only file may be in a disc folder
                let dir = dirname(&g[0]).to_string();
                let beside = metadata::chapters_files(names.get(&dir).map_or(&[][..], Vec::as_slice));
                out.push(Candidate {
                    path: g[0].clone(),
                    kind: Kind::File,
                    root: root.into(),
                    exclusive,
                    chapters_file: metadata::find_chapters_file(&g[0], exclusive, &beside),
                    images: images_of(&dir),
                    files: g,
                });
            } else {
                let path = if std::mem::take(&mut first_folder_book) {
                    folder.to_string()
                } else {
                    // a second book in the same folder needs a name of its own
                    let album = self.albums.album(&self.sys, &g[0]);
                    format!("{folder}::{}", if album.is_empty() { out.len().to_string() } else { album })
                };
                let images = images_of(folder);
                let (kind, root) = (Kind::Folder, root.into());
                out.push(Candidate { path, kind, files: g, root, exclusive: alone, chapters_file: None, images });
            }
        }
    }

    pub fn cover_cache_path(&self, book: &str, ext: &str) -> PathBuf {
        self.dirs.covers().join(hex(&Sha1::digest(book)) + ext)
    }

    /// Read all files of a book.
    pub fn build_book(&self, c: &Candidate) -> Scanned {
        let mut infos: Vec<FileInfo> = Vec::with_capacity(c.files.len());
        for f in &c.files {
            let mut info = self.albums.info(&self.sys, f);
            if infos.iter().any(|i| i.cover.is_some()) {
                info.cover = None; // only the first one is used
            }
            infos.push(info);
        }
        let guess = metadata::guess_from_path(folder_of(&c.path), &c.root);
        let tag = |keys: &[&str]| keys.iter().find_map(|k| infos.iter().find_map(|i| i.tags.get(k))).cloned();
        let single = c.kind == Kind::File;
        let some = |s: Option<String>| s.filter(|s| !s.is_empty());

        let title = tag(if single { &["title", "album"] } else { &["album"] });
        let author = tag(if single { &["artist", "albumartist"] } else { &["albumartist", "artist"] });
        let titles = title.iter().cloned().chain(tag(&["album"]).filter(|_| title.is_some())).collect();
        let tagged = Tagged { titles, author: author.clone().unwrap_or_default() };
        let title = title.or_else(|| some(guess.title)).unwrap_or_else(|| stem(&c.path).into());
        let (title, suffix) = metadata::split_series_suffix(&title);
        let (suffix_series, suffix_index) = suffix.unzip();
        let author = author.or_else(|| some(guess.author)).unwrap_or_default();
        let narrator = tag(&["narrator"]).or_else(|| some(guess.narrator));
        let composer = || tag(&["composer"]).filter(|n| casefold(n) != casefold(&author));
        let narrator = narrator.or_else(composer).unwrap_or_default();
        let series = tag(&["series"]).or(some(suffix_series)).or(some(guess.series)).unwrap_or_default();
        let series_index =
            tag(&["series_index"]).or(some(suffix_index)).or(some(guess.series_index)).unwrap_or_default();
        let year = tag(&["year"]).or(some(guess.year)).unwrap_or_default().chars().take(4).collect();

        if single && let Some(i) = infos.first_mut() {
            // a chapters file beside the book wins over the tags
            let fixed = c.chapters_file.as_deref().map(metadata::read_chapters_file).unwrap_or_default();
            i.chapters = if fixed.len() >= 2 {
                metadata::clean_chapters(fixed, i.duration)
            } else {
                metadata::name_credits(std::mem::take(&mut i.chapters), i.duration)
            };
        }
        let (mut tracks, mut marks, mut offset) = (Vec::new(), Vec::new(), 0.0);
        for i in &infos {
            let own = i.tags.get("title").filter(|t| single || **t != title);
            let name = own.cloned().unwrap_or_else(|| metadata::clean_track_title(stem(&i.path)));
            if i.chapters.len() > 1 {
                marks.extend(i.chapters.iter().map(|(start, t)| (t.clone(), offset + start)));
            } else if single {
                marks.push((i.chapters.first().map_or(&title, |c| &c.1).clone(), offset));
            } else {
                marks.push((name.clone(), offset));
            }
            tracks.push(Track { path: i.path.clone(), duration: i.duration, offset, title: name });
            offset += i.duration;
        }
        let last = marks.len().saturating_sub(1);
        let ends: Vec<f64> = marks.iter().skip(1).map(|m| m.1).chain([offset]).collect();
        let chapters = marks.into_iter().zip(ends).enumerate();
        let chapters = chapters
            .filter(|(i, ((_, start), end))| end - start > 0.05 || *i == last)
            .map(|(_, ((title, start), end))| Chapter { title, start, end })
            .collect();
        let (cover_path, cover_source) = self.cover_for(c, infos).unzip();
        Scanned {
            path: c.path.clone(),
            root: c.root.clone(),
            kind: c.kind,
            title,
            author,
            narrator,
            series,
            series_index,
            year,
            duration: offset,
            tracks,
            chapters,
            signature: c.signature(),
            fingerprint: fingerprint(&c.files),
            cover_path,
            cover_source,
            tagged,
        }
    }

    fn cover_for(&self, c: &Candidate, infos: Vec<FileInfo>) -> Option<(String, String)> {
        if let Some(path) = c.local_cover() {
            return Some((path, "local".into()));
        }
        let (data, mime) = infos.into_iter().find_map(|i| i.cover).filter(|(d, _)| !d.is_empty())?;
        let path = self.cover_cache_path(&c.path, if mime == "image/png" { ".png" } else { ".jpg" });
        // the same picture again: leave the file, and the thumbnails made from it, alone
        if std::fs::read(&path).is_ok_and(|old| old == data) {
            return Some((path.to_string_lossy().into_owned(), "embedded".into()));
        }
        match write_atomic(&path, &data) {
            Ok(()) => Some((path.to_string_lossy().into_owned(), "embedded".into())),
            Err(e) => {
                log::warn!("cannot keep a cover: {e}");
                None
            }
        }
    }

    /// Bring the library up to date. `full` reads every book again.
    pub fn scan(&self, db: &Database, full: bool, progress: &(dyn Fn(usize, usize) + Sync)) -> Stats {
        let mut run = Run {
            db,
            full,
            progress,
            stats: Stats::default(),
            seen: HashSet::new(),
            folder_ids: Map::new(),
            mounts: BTreeSet::new(),
            changed: HashMap::new(),
        };
        if let Err(e) = self.run(&mut run) {
            log::error!("library scan failed: {e}");
            run.stats.errors += 1;
        }
        locked(&self.albums.infos).clear();
        let s = &run.stats;
        log::info!("scan finished: {} added, {} updated, {} removed", s.added.len(), s.updated, s.removed);
        run.stats
    }

    fn run(&self, run: &mut Run) -> Result<()> {
        let db = run.db;
        self.albums.load(&self.dirs.albums());
        let roots = db.folders()?;
        let mut gone = self.opened(run, &roots)?;
        for stale in db.roots()?.iter().filter(|r| !roots.contains(r) && *r != OPENED_ROOT) {
            run.stats.removed += db.hide_books(stale)?;
        }
        let ids = object(db.setting("folder_ids"));
        run.folder_ids = ids.iter().filter(|(r, _)| roots.contains(r)).map(|(r, i)| (r.clone(), i.clone())).collect();
        let noted = db.setting("mounts");
        let mounts: BTreeSet<String> =
            noted.as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect();
        run.mounts = mounts.iter().filter(|m| roots.iter().any(|r| inside(m, r))).cloned().collect();
        for root in &roots {
            gone.extend(self.scan_root(run, root)?);
        }
        if run.mounts != mounts {
            db.set_setting("mounts", &json!(run.mounts))?;
        }
        if run.folder_ids != ids {
            db.set_setting("folder_ids", &Value::Object(run.folder_ids.clone()))?;
        }
        self.sys.tell("settle", "");
        let renamed = renamed(run, &roots)?;
        part_swapped(run, &gone, &renamed)?;
        self.sys.tell("parted", "");
        settle_gone(run, gone, renamed)?;
        forget_drives(db)?;
        let noted = object(db.setting(HALF_WRITTEN));
        if !noted.is_empty() {
            // the id of a deleted book may be given to another one
            let left: HashSet<String> = db.fingerprints()?.iter().map(|b| b.0.to_string()).collect();
            db.update_setting(
                HALF_WRITTEN,
                Map::new(),
                &noted.keys().filter(|i| !left.contains(*i)).cloned().collect(),
            )?;
        }
        self.albums.save(&self.dirs.albums(), &run.seen);
        Ok(())
    }

    /// Books opened directly ("Open With") have no library folder. Returns those whose files are gone, deleted or
    /// on a drive that isn't there. They come back with their files.
    fn opened(&self, run: &mut Run, roots: &[String]) -> Result<Gone> {
        let db = run.db;
        let drives = object(db.setting(OPENED_FROM));
        let shown = db.known_books(OPENED_ROOT)?;
        let mut hidden = db.known_books(REMOVED_ROOT)?;
        hidden.retain(|path, _| drives.contains_key(path) && !roots.iter().any(|r| inside(path, r)));
        let mut files = db.files(OPENED_ROOT)?;
        files.extend(db.files(REMOVED_ROOT)?);
        let (mut gone, mut notes) = (Gone::new(), Map::new());
        let all: Vec<(&String, i64, bool)> = shown
            .iter()
            .map(|(p, (id, _))| (p, *id, true))
            .chain(hidden.iter().filter(|(p, _)| !shown.contains_key(*p)).map(|(p, (id, _))| (p, *id, false)))
            .collect();
        for (path, id, is_shown) in all {
            let (place, drive) = (folder_of(path), drives.get(path).unwrap_or(&Value::Null));
            let (before, now) = (self.sys.drives.is_here(drive, place), self.sys.drives.drive_of(place));
            let mut there = self.exists(place);
            let any = files.get(path).is_some_and(|f| f.iter().any(|f| self.exists(f) == Some(true)));
            if there == Some(true) && any {
                notes.insert(path.clone(), now);
            } else if there == Some(true) && !drive.is_null() && !before {
                there = Some(false); // the empty folder the drive is mounted on
            }
            if there == Some(false) {
                notes.insert(path.clone(), drive.clone());
                if is_shown {
                    gone.insert(id, path.clone());
                }
            } else if there == Some(true) && !is_shown {
                db.show(id, OPENED_ROOT)?;
                run.stats.updated += 1;
            }
        }
        db.update_setting(OPENED_FROM, notes, &HashSet::new())?;
        Ok(gone)
    }

    /// None if there is no telling, because of a read error.
    fn exists(&self, path: &str) -> Option<bool> {
        if self.sys.broken.iter().any(|b| inside(path, b)) {
            return None;
        }
        match std::fs::metadata(path) {
            Ok(_) => Some(true),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                Some(false)
            }
            Err(e) => {
                log::warn!("cannot read {path}: {e}");
                None
            }
        }
    }

    /// Import new and changed books; returns the books that are no longer there.
    fn scan_root(&self, run: &mut Run, root: &str) -> Result<Gone> {
        let db = run.db;
        let is_dir = || Path::new(root).is_dir();
        if !is_dir() {
            log::warn!("library folder {root} is not available; keeping its books");
            return Ok(Gone::new());
        }
        let mut unreadable = Vec::new();
        for m in &run.mounts {
            let _ = std::fs::metadata(join(m, ".")); // wakes a drive that is mounted on demand
        }
        let mounted = self.sys.drives.mounts_in(root);
        self.sys.tell("discover", root);
        let mut candidates = self.discover(root, &mut unreadable);
        self.sys.tell("walked", root);
        if !is_dir() {
            log::warn!("library folder {root} went away during the scan; keeping its books");
            return Ok(Gone::new());
        }
        let mounted_since = self.sys.drives.mounts_in(root);
        run.mounts.extend(mounted.union(&mounted_since).cloned());
        // not mounted all the time: the search may have seen the empty folder below
        let always: BTreeSet<&String> = mounted.intersection(&mounted_since).collect();
        let unmounted: BTreeSet<String> =
            run.mounts.iter().filter(|m| inside(m, root) && !always.contains(m)).cloned().collect();
        let known = db.known_books(root)?;
        let id = (self.sys.folder_id)(root);
        if !candidates.is_empty() {
            run.folder_ids.insert(root.into(), id);
        } else if !known.is_empty()
            && !(self.sys.list(root).is_ok() && *run.folder_ids.get(root).unwrap_or(&Value::Null) == id)
        {
            // an unreadable network folder, or the empty folder a drive is usually mounted on
            log::warn!("library folder {root} is empty and not the one seen before; keeping its books");
            return Ok(Gone::new());
        }
        let away: BTreeSet<String> = unmounted.iter().cloned().chain(unreadable).collect();
        let held = held(db, root, &candidates, &away)?;
        let held_files: HashSet<&String> = held.values().flatten().collect();
        // a mount folder that isn't one any more and misses no book is an ordinary folder
        for m in unmounted.difference(&mounted_since) {
            if !held_files.iter().any(|f| inside(f, m)) {
                run.mounts.remove(m);
            }
        }
        // part of a held book may still be there; it is neither a change nor a book of its own
        candidates.retain(|c| {
            !held.contains_key(&c.path)
                && (known.contains_key(&c.path) || !c.files.iter().all(|f| held_files.contains(f)))
        });
        run.seen.extend(candidates.iter().flat_map(|c| &c.files).chain(held_files.iter().copied()).cloned());

        let (covers, hidden) = (db.covers(root)?, db.known_books(REMOVED_ROOT)?);
        let total = candidates.len();
        let mut todo: Vec<(usize, &Candidate, Option<i64>)> = Vec::new();
        for (n, c) in candidates.iter().enumerate() {
            let old = known.get(&c.path);
            if let Some((id, signature)) = old
                && cover_is_current(run, c, *id, &covers)?
                && !run.full
                && signature.as_deref() == Some(c.signature().as_str())
            {
                (run.progress)(n + 1, total);
                continue;
            }
            todo.push((n + 1, c, old.map(|o| o.0)));
        }
        let mut files: Option<Before> = None;
        // reading tags is mostly waiting for the disk, so a few threads read ahead
        for batch in todo.chunks(THREADS * 4) {
            let built = parallel(batch, |(_, c, _)| self.build_book(c));
            for ((n, c, old), data) in batch.iter().zip(built) {
                if let Some(id) = old.or_else(|| hidden.get(&c.path).map(|h| h.0)) {
                    if files.is_none() {
                        let mut all = db.files(REMOVED_ROOT)?;
                        all.extend(db.files(root)?);
                        files = Some((all, db.fingerprints()?.into_iter().map(|(i, _, fp)| (i, fp)).collect()));
                    }
                    let before = files.as_ref().and_then(|f| f.0.get(&c.path)).map_or(&[][..], Vec::as_slice);
                    note_shrunk(db, id, before, &c.files)?;
                    let same = files.as_ref().and_then(|f| f.1.get(&id)).is_some_and(|fp| *fp == data.fingerprint);
                    if !same && let Some(row) = note_half_written(db, id, &data)? {
                        run.changed.insert(id, (row, data.clone()));
                    }
                }
                match db.upsert_book(&data) {
                    Ok(_) if old.is_some() => run.stats.updated += 1,
                    Ok(id) => run.stats.added.push(id),
                    Err(e) => {
                        log::error!("failed to import {}: {e}", c.path);
                        run.stats.errors += 1;
                    }
                }
                (run.progress)(*n, total);
            }
        }
        locked(&self.albums.infos).clear();
        let found: HashSet<&String> = candidates.iter().map(|c| &c.path).collect();
        let left = known.iter().filter(|(p, _)| !found.contains(p) && !held.contains_key(*p));
        Ok(left.map(|(path, (id, _))| (*id, path.clone())).collect())
    }

    /// The book a file or folder opened from outside belongs to.
    pub fn candidate_for(&self, path: &str, roots: &[String]) -> Option<Candidate> {
        let path = realpath(path);
        let root = roots.iter().find(|r| inside(&path, r)).cloned();
        if Path::new(&path).is_dir() {
            let mut found = self.discover(&path, &mut Vec::new());
            for c in &mut found {
                c.root = root.clone().unwrap_or_else(|| dirname(&path).into());
            }
            // a folder book itself, or the first book inside it
            let i = found.iter().position(|c| c.path == path).unwrap_or(0);
            return (i < found.len()).then(|| found.swap_remove(i));
        }
        if !AUDIO_EXTS.contains(&splitext(&path).1.to_lowercase().as_str()) || !Path::new(&path).is_file() {
            return None;
        }
        let folder = dirname(&path).to_string();
        let names = metadata::list_names(&folder);
        let images = Arc::new(metadata::images_in(&folder, &names));
        let files: Vec<String> = audio_in(&names).iter().map(|n| join(&folder, n)).collect();
        let alone = files.len() == 1;
        let group = self.group_files(&files).into_iter().find(|g| g.contains(&path));
        if let Some(files) = group.as_ref().filter(|g| g.len() > 1).cloned() {
            let root = root.unwrap_or_else(|| dirname(&folder).into());
            return Some(Candidate {
                path: folder,
                kind: Kind::Folder,
                files,
                root,
                exclusive: true,
                chapters_file: None,
                images,
            });
        }
        let exclusive = group.is_some() && alone;
        let beside = if group.is_some() { metadata::chapters_files(&names) } else { vec![] };
        Some(Candidate {
            chapters_file: metadata::find_chapters_file(&path, exclusive, &beside),
            files: vec![path.clone()],
            path,
            kind: Kind::File,
            root: root.unwrap_or(folder),
            exclusive,
            images,
        })
    }

    /// The id of the book a file or folder opened from outside belongs to. It is imported if needed.
    pub fn open_book(&self, db: &Database, path: &str) -> Result<Option<i64>> {
        let roots = db.folders()?;
        let Some(c) = self.candidate_for(path, &roots) else { return Ok(None) };
        let books = db.all_books()?;
        let holds = |b: &Book| c.files.iter().all(|f| b.tracks.iter().any(|t| t.path == *f));
        // a disc folder, or the second book of a folder, is known under another path
        let mut book = books.iter().find(|b| b.path == c.path);
        if !book.is_some_and(holds) {
            book = books.iter().find(|b| holds(b)).or(book);
        }
        if let Some(b) = book {
            let id = self.changed_since(db, b, &c)?;
            return self.instead_of_a_gone_one(db, id, &roots).map(Some);
        }
        let mut data = self.build_book(&c);
        let outside = !roots.iter().any(|r| c.path != *r && inside(&c.path, r));
        if outside {
            data.root = OPENED_ROOT.into();
        }
        let id = db.upsert_book(&data)?; // a hidden one with this path is back now
        if outside {
            let note = Map::from_iter([(c.path.clone(), self.sys.drives.drive_of(&c.path))]);
            db.update_setting(OPENED_FROM, note, &HashSet::new())?;
        }
        self.instead_of_a_gone_one(db, id, &roots).map(Some)
    }

    /// The id of what is in the place of a known book now: a new one if a different book was saved over it and no scan
    /// has seen that yet. Books outside the library folders are read again here, no scan does it.
    fn changed_since(&self, db: &Database, book: &Book, c: &Candidate) -> Result<i64> {
        let Some(row) = db.row(book.id)? else { return Ok(book.id) };
        let elsewhere = |t: &Track| !c.files.contains(&t.path) && self.exists(&t.path) != Some(false);
        if book.path != c.path || field(&row, "signature") == c.signature() || book.tracks.iter().any(elsewhere) {
            return Ok(book.id);
        }
        let mut data = self.build_book(c);
        data.root = field(&row, "root").into();
        let opened = row.get("root").and_then(Value::as_str) == Some(OPENED_ROOT);
        let old = as_it_was(db, book.id, row)?;
        if another_book(&old, &data) {
            log::info!("another book was saved over book {}", book.id);
            let new = db.detach(&old, &data)?;
            db.update_setting(HALF_WRITTEN, Map::new(), &HashSet::from([book.id.to_string()]))?;
            return Ok(new);
        }
        if opened && !half_written(&old, &data) {
            db.upsert_book(&data)?;
        }
        Ok(book.id)
    }

    /// A book opened for the first time may be a known one that was moved or renamed since the last scan, or on a
    /// stick that is mounted under another name now. Returns the id of the one that stays.
    fn instead_of_a_gone_one(&self, db: &Database, id: i64, roots: &[String]) -> Result<i64> {
        let books = db.fingerprints()?;
        let Some((_, path, fp)) = books.iter().find(|b| b.0 == id) else { return Ok(id) };
        if !db.untouched()?.get(fp).is_some_and(|same| same.contains_key(&id)) {
            return Ok(id);
        }
        let (drives, mounts) = (object(db.setting(OPENED_FROM)), db.setting("mounts"));
        let mounts: Vec<&str> = mounts.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut root_of: HashMap<i64, &str> = HashMap::new();
        for r in roots.iter().map(String::as_str).chain([OPENED_ROOT, REMOVED_ROOT]) {
            root_of.extend(db.known_books(r)?.values().map(|(i, _)| (*i, r)));
        }
        let mut best: Option<(usize, i64)> = None;
        for (i, p, _) in books.iter().filter(|b| b.2 == *fp && b.0 != id) {
            let gone = match root_of.get(i) {
                None => false,
                Some(r) => *r == REMOVED_ROOT || self.files_gone(p, r, drives.get(p), &mounts),
            };
            let same = same_ending(path, p);
            if gone && best.is_none_or(|(b, _)| same > b) {
                best = Some((same, *i));
            }
        }
        let Some((_, old)) = best else { return Ok(id) };
        db.adopt(old, id)?;
        Ok(old)
    }

    /// A book is no longer in its place, and not only because a drive isn't there.
    fn files_gone(&self, path: &str, root: &str, drive: Option<&Value>, mounts: &[&str]) -> bool {
        let place = folder_of(path);
        if self.exists(place) != Some(false) {
            return false;
        }
        if root == OPENED_ROOT {
            return self.sys.drives.is_here(drive.unwrap_or(&Value::Null), place);
        }
        let away = |m: &&str| inside(place, m) && !self.sys.drives.mounts_in(m).contains(*m);
        Path::new(root).is_dir() && !mounts.iter().any(away)
    }
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// How many of the last parts of two paths are equal.
fn same_ending(a: &str, b: &str) -> usize {
    a.rsplit('/').zip(b.rsplit('/')).take_while(|(x, y)| x == y).count()
}

fn forget_drives(db: &Database) -> Result<()> {
    let noted = object(db.setting(OPENED_FROM));
    if !noted.is_empty() {
        let mut books = db.known_books(OPENED_ROOT)?;
        books.extend(db.known_books(REMOVED_ROOT)?);
        let drop = noted.keys().filter(|p| !books.contains_key(*p)).cloned().collect();
        db.update_setting(OPENED_FROM, Map::new(), &drop)?;
    }
    Ok(())
}

/// A file manager may move a book to another drive file by file, and a scan in between sees it shrink here and
/// grow there. Keeps in mind what the whole book looked like.
fn note_shrunk(db: &Database, id: i64, before: &[String], now: &[String]) -> Result<()> {
    let (before, now): (HashSet<&String>, HashSet<&String>) = (before.iter().collect(), now.iter().collect());
    let key = id.to_string();
    let noted = object(db.setting(SHRUNK)).contains_key(&key);
    if now.is_subset(&before) && now.len() < before.len() {
        if !noted {
            let fp = db.fingerprints()?.into_iter().find(|f| f.0 == id).map(|f| f.2);
            db.update_setting(SHRUNK, Map::from_iter([(key, json!(fp))]), &HashSet::new())?;
        }
    } else if noted && !now.is_subset(&before) {
        db.update_setting(SHRUNK, Map::new(), &HashSet::from([key]))?;
    }
    Ok(())
}

/// The row of a book, with what was in its place before the files were half replaced, if they were and nobody has
/// listened to it since.
fn as_it_was(db: &Database, id: i64, mut row: StoredRow) -> Result<StoredRow> {
    if let Some(Value::Array(noted)) = object(db.setting(HALF_WRITTEN)).remove(&id.to_string())
        && let [heard, Value::Object(before)] = &noted[..]
        && before.get("path") == row.get("path")
        && heard.as_f64() == Some(db.last_played(id)?)
    {
        row.extend(before.iter().filter(|(k, _)| *k != "root").map(|(k, v)| (k.clone(), v.clone())));
    }
    Ok(row)
}

/// A scan may see files that are still being copied over the old ones. Keeps in mind which book was there before.
/// Returns the row of that one.
fn note_half_written(db: &Database, id: i64, data: &Scanned) -> Result<Option<StoredRow>> {
    let Some(row) = db.row(id)? else { return Ok(None) };
    let old = as_it_was(db, id, row)?;
    let key = id.to_string();
    if half_written(&old, data) {
        let cols = SCANNED.iter().chain(&["cover_path", "cover_source"]);
        let noted: StoredRow = cols.map(|c| (c.to_string(), old.get(*c).cloned().unwrap_or(Value::Null))).collect();
        let note = Map::from_iter([(key, json!([db.last_played(id)?, noted]))]);
        db.update_setting(HALF_WRITTEN, note, &HashSet::new())?;
    } else {
        db.update_setting(HALF_WRITTEN, Map::new(), &HashSet::from([key]))?;
    }
    Ok(Some(old))
}

/// Other audio in the place of a known book is mostly the same book: converted, tagged or cut anew. It keeps everything
/// then, and also when there is no telling. It is another book if
///
/// * the old audio turned up in a new place in this scan, and what is here now was another book in the library before,
///   or has another title and length
/// * or it has another title and length, and was a book that somebody listened to before
/// * or everything speaks for another book, see another_book(); the old audio may be nowhere then
///
/// The old book is taken out of the place then; settle_gone() gives it the one its audio is in.
fn part_swapped(run: &mut Run, gone: &Gone, renamed: &HashSet<i64>) -> Result<()> {
    let db = run.db;
    let mut all = std::mem::take(&mut run.changed);
    if all.is_empty() {
        return Ok(());
    }
    let books = db.fingerprints()?; // last listened to first
    let changed: Vec<(i64, StoredRow, Scanned)> =
        books.iter().filter_map(|b| all.remove(&b.0).map(|(old, new)| (b.0, old, new))).collect();
    let now: HashMap<i64, &str> = books.iter().map(|b| (b.0, b.2.as_str())).collect();
    let untouched: HashSet<i64> = db.untouched()?.into_values().flat_map(BTreeMap::into_keys).collect();
    let is_changed = |i: &i64| changed.iter().any(|c| c.0 == *i);
    let mut away: HashSet<i64> = gone.keys().chain(renamed).copied().collect();
    away.extend(db.known_books(REMOVED_ROOT)?.values().map(|b| b.0));
    away.retain(|i| now.contains_key(i) && !is_changed(i));
    let added = run.stats.added.iter().copied();
    let added: Vec<i64> = added
        .filter(|i| untouched.contains(i) && !is_changed(i) && !away.contains(i) && now.contains_key(i))
        .collect();
    let mut was: HashMap<i64, &str> = away.iter().map(|i| (*i, now[i])).collect();
    was.extend(changed.iter().map(|(i, old, _)| (*i, field(old, "fingerprint"))));

    struct Verdict {
        other: bool,
        /// The books this audio belonged to before.
        from: Vec<i64>,
    }
    let mut verdicts = HashMap::new();
    let mut swapped = Vec::new();
    for (i, old, new) in &changed {
        let title = other_title(old, new);
        let other = title == Some(true) && other_audio(old, new);
        let from: Vec<i64> = was.iter().filter(|(k, fp)| *k != i && **fp == new.fingerprint).map(|w| *w.0).collect();
        if other || (!from.is_empty() && title != Some(false)) {
            swapped.push(*i);
        }
        verdicts.insert(*i, Verdict { other, from });
    }
    loop {
        // one leaving may take the place from another
        let mut free: HashMap<&str, i64> = HashMap::new();
        for i in added.iter().chain(&swapped) {
            *free.entry(now[i]).or_default() += 1;
        }
        for i in &away {
            *free.entry(was[i]).or_default() -= 1;
        }
        let mut stay = HashSet::new();
        for i in &swapped {
            let places = free.entry(was[i]).or_default();
            let v = &verdicts[i];
            let known = |k: &i64| !untouched.contains(k) && (away.contains(k) || swapped.contains(k));
            if *places > 0 {
                *places -= 1;
            } else if !(v.other && v.from.iter().any(known)) {
                stay.insert(*i);
            }
        }
        if stay.is_empty() {
            break;
        }
        swapped.retain(|i| !stay.contains(i));
    }
    let clear = changed.iter().filter(|(i, old, new)| !swapped.contains(i) && another_book(old, new));
    let clear: Vec<i64> = clear.map(|c| c.0).collect();
    // all of them first, so that every place is free when settle_gone() looks for them
    for i in swapped.iter().chain(&clear) {
        let Some((_, old, new)) = changed.iter().find(|c| c.0 == *i) else { continue };
        let id = db.detach(old, new)?;
        log::info!("another book is in the place of book {i}");
        run.stats.added.retain(|a| a != i);
        run.stats.added.push(id);
    }
    Ok(())
}

/// The known books with files that are missing only because a folder in `away` isn't mounted or can't be read.
/// They stay as they are.
fn held(
    db: &Database,
    root: &str,
    found: &[Candidate],
    away: &BTreeSet<String>,
) -> Result<HashMap<String, Vec<String>>> {
    if away.is_empty() {
        return Ok(HashMap::new());
    }
    let there: HashMap<&String, &Vec<String>> = found.iter().map(|c| (&c.path, &c.files)).collect();
    let mut held = db.files(root)?;
    held.retain(|path, files| {
        let now = there.get(path);
        files.iter().filter(|f| !now.is_some_and(|n| n.contains(f))).any(|f| away.iter().any(|d| inside(f, d)))
    });
    if !held.is_empty() {
        log::warn!("{away:?} not mounted or not readable; keeping {} books", held.len());
    }
    Ok(held)
}

/// Look for a new or removed image beside a known book. False if the book has to be read again, because it may
/// have a cover inside.
fn cover_is_current(run: &mut Run, c: &Candidate, id: i64, covers: &Covers) -> Result<bool> {
    let (path, source) = covers.get(&id).cloned().unwrap_or_default();
    let source = source.as_deref();
    if source.is_some_and(|s| USER_COVER_SOURCES.contains(&s)) {
        return Ok(true);
    }
    match c.local_cover() {
        Some(local) if path.as_ref() != Some(&local) => {
            run.db.set_cover(id, Some(&local), Some("local"))?;
            run.stats.updated += 1;
        }
        None if source == Some("local") => {
            run.db.set_cover(id, None, None)?;
            return Ok(false);
        }
        _ => {}
    }
    Ok(true)
}

/// Ids of the books in library folders that are now another library folder. A folder that is only missing (a drive
/// that isn't plugged in) is not one of them, even if there is a copy.
fn renamed(run: &Run, roots: &[String]) -> Result<HashSet<i64>> {
    let recorded = |i: &&Value| i.get(1).and_then(Value::as_u64).is_some_and(|t| t != 0);
    let there: Vec<&Value> =
        run.folder_ids.iter().filter(|(r, _)| Path::new(r).is_dir()).map(|(_, i)| i).filter(recorded).collect();
    let mut out = HashSet::new();
    for r in roots {
        if run.folder_ids.get(r).is_some_and(|i| there.contains(&i)) && !Path::new(r).is_dir() {
            out.extend(run.db.known_books(r)?.values().map(|(id, _)| *id));
        }
    }
    Ok(out)
}

/// Books whose files are no longer where they were: moved, or not there any more. Decided after every folder has
/// been scanned, because a book may have moved from one to another. Books of renamed and removed library folders are
/// looked for as well.
///
/// A book that isn't found leaves the library, but what the listener left in it is kept: there is no telling a
/// deleted book from one on a drive that nobody noted, or that was swapped.
fn settle_gone(run: &mut Run, mut gone: Gone, renamed: HashSet<i64>) -> Result<()> {
    let db = run.db;
    let books = db.fingerprints()?;
    // some may have been opened from the file manager in their new place while the scan was running
    gone.retain(|i, path| books.iter().any(|b| b.0 == *i && b.1 == *path));
    let mut waiting = renamed;
    waiting.extend(db.known_books(REMOVED_ROOT)?.values().map(|(id, _)| *id));
    let mut shrunk = object(db.setting(SHRUNK));
    if gone.is_empty() && waiting.is_empty() {
        return Ok(());
    }
    // the same audio in another place, not listened to or edited there yet
    let mut places: HashMap<String, BTreeMap<i64, String>> = db.untouched()?;
    for found in places.values_mut() {
        found.retain(|i, _| !gone.contains_key(i) && !waiting.contains(i));
    }
    let mut missing = Vec::new();
    let first = books.iter().filter(|b| gone.contains_key(&b.0));
    let then = books.iter().filter(|b| waiting.contains(&b.0) && !gone.contains_key(&b.0));
    for (old_id, path, fp) in first.chain(then) {
        let key = old_id.to_string();
        let whole = shrunk.get(&key).and_then(Value::as_str).unwrap_or("").to_string();
        let has = |fp: &str| places.get(fp).is_some_and(|p| !p.is_empty());
        let place = if has(&whole) {
            shrunk.remove(&key); // whole again
            whole
        } else if has(fp) {
            fp.clone()
        } else {
            if gone.contains_key(old_id) {
                missing.push(*old_id);
            }
            continue;
        };
        let Some(new) = places.get_mut(&place) else { continue };
        // of several copies the one that is called the same
        let Some(new_id) = new.iter().max_by_key(|(i, p)| (same_ending(path, p), **i)).map(|(i, _)| *i) else {
            continue;
        };
        new.remove(&new_id);
        log::info!("book {old_id} moved; keeping its progress");
        db.adopt(*old_id, new_id)?;
        run.stats.added.retain(|i| *i != new_id);
        run.stats.updated += 1;
    }
    db.hide(&missing)?;
    let noted = object(db.setting(SHRUNK));
    if !noted.is_empty() {
        let left: HashSet<String> = db.fingerprints()?.iter().map(|f| f.0.to_string()).collect();
        let drop = noted.keys().filter(|i| !shrunk.contains_key(*i) || !left.contains(*i)).cloned().collect();
        db.update_setting(SHRUNK, Map::new(), &drop)?;
    }
    run.stats.removed += missing.len();
    Ok(())
}
