//! Covers and details: chosen by the listener, found online by itself, and written into the audio files when asked to.
use super::{Lectern, report};
use crate::events::Event;
use adw::prelude::*;
use gtk::{gio, glib};
use lectern_core::consts::Dirs;
use lectern_core::covers;
use lectern_core::coversearch::{self, Error};
use lectern_core::db::now;
use lectern_core::models::{Book, Kind};
use lectern_core::pyjson::truthy;
use lectern_core::tags::{self, Change};
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Books are asked for again after a week.
const AGAIN_AFTER: f64 = 7.0 * 86400.0;

/// Finds covers for books without one, one after the other in the background.
#[derive(Default)]
pub struct Fetcher {
    jobs: OnceCell<async_channel::Sender<Book>>,
    waiting: RefCell<HashSet<i64>>,
}

/// Held while a file is written, and whether to stop after it.
pub type Busy = (Mutex<()>, AtomicBool);

enum Outcome {
    Found(String),
    Nothing,
    /// No network, or a picture that couldn't be read: say nothing and try again at the next scan.
    Failed,
}

fn look(dirs: &Dirs, b: &Book, offline_until: &mut Option<Instant>) -> Outcome {
    if offline_until.is_some_and(|t| Instant::now() < t) {
        return Outcome::Failed;
    }
    let found = coversearch::best(&b.title, &b.author).and_then(|found| {
        let Some(f) = found else { return Ok(None) };
        let data = coversearch::fetch_image(&f.full, 2048)?;
        log::info!("a cover from {} (score {:.2})", f.source.name(), f.score);
        covers::keep(dirs, b.id, &b.path, &data, now() as u64).map(Some).map_err(|e| Error::Other(e.to_string()))
    });
    match found {
        Ok(Some(path)) => Outcome::Found(path.to_string_lossy().into_owned()),
        Ok(None) => Outcome::Nothing,
        Err(Error::Offline(_)) => {
            log::info!("offline; pausing the automatic cover search");
            *offline_until = Some(Instant::now() + Duration::from_secs(300));
            Outcome::Failed
        }
        Err(e) => {
            log::warn!("cannot get a cover: {e}");
            Outcome::Failed
        }
    }
}

fn miss_key(b: &Book) -> String {
    format!("{}|{}|{}", b.id, b.title, b.author)
}

impl Lectern {
    /// After a scan: look for the covers that are missing.
    pub(super) fn fetch_covers(self: &Rc<Self>) {
        if !self.flag("cover_auto_fetch") || !self.flag("cover_auto_pick") {
            return;
        }
        let misses = self.setting("cover_misses");
        for b in self.books() {
            let missed = misses[&miss_key(&b)].as_f64().unwrap_or(0.0);
            let has_one = b.cover_path.as_ref().is_some_and(|p| !p.is_empty());
            if !has_one && now() - missed > AGAIN_AFTER && self.fetcher.waiting.borrow_mut().insert(b.id) {
                let _ = self.fetcher.jobs.get_or_init(|| self.start_fetching()).try_send(b);
            }
        }
    }

    fn start_fetching(self: &Rc<Self>) -> async_channel::Sender<Book> {
        let (jobs, todo) = async_channel::unbounded::<Book>();
        let (answer, answers) = async_channel::unbounded();
        let dirs = self.dirs.clone();
        std::thread::spawn(move || {
            let mut offline_until = None;
            while let Ok(b) = todo.recv_blocking() {
                let outcome = look(&dirs, &b, &mut offline_until);
                let failed = matches!(outcome, Outcome::Failed);
                if answer.send_blocking((b.id, outcome)).is_err() {
                    return;
                }
                if !failed {
                    std::thread::sleep(Duration::from_millis(500)); // be polite to free services
                }
            }
        });
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((id, outcome)) = answers.recv().await {
                let Some(app) = me.upgrade() else { return };
                app.fetcher.waiting.borrow_mut().remove(&id);
                match outcome {
                    // the listener may have chosen one in the meantime
                    Outcome::Found(path) if app.db.cover_source(id).is_ok_and(|s| s.is_none_or(|s| s.is_empty())) => {
                        app.set_cover(id, &path, "online");
                    }
                    Outcome::Nothing => app.remember_miss(id),
                    _ => {}
                }
            }
        });
        jobs
    }

    fn remember_miss(&self, id: i64) {
        let Some(b) = self.book(id) else { return };
        let mut misses = match self.setting("cover_misses") {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        misses.insert(miss_key(&b), json!(now()));
        self.set_setting("cover_misses", Value::Object(misses));
    }

    pub fn set_cover(&self, id: i64, path: &str, source: &str) {
        crate::ui::cover::forget(path);
        report("the cover", self.db.set_cover(id, Some(path), Some(source)));
        if self.player.is_loaded(id) {
            self.player.edit_book(|b| b.cover_path = Some(path.to_string()));
            self.events.emit(&Event::Book);
        }
        self.events.emit(&Event::BookUpdated(id));
    }

    /// After a scan: show pictures that were replaced by others with the same name.
    pub(super) fn look_at_covers(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let paths = crate::ui::cover::replaced().await;
            let Some(app) = me.upgrade().filter(|_| !paths.is_empty()) else { return };
            paths.iter().for_each(|p| crate::ui::cover::forget(p));
            if app.player.book().and_then(|b| b.cover_path.clone()).is_some_and(|p| paths.contains(&p)) {
                app.events.emit(&Event::Book);
            }
            app.events.emit(&Event::Library);
        });
    }

    /// Use the picture in this file as the book's cover.
    pub fn choose_cover(&self, book: &Book, file: &std::path::Path) -> bool {
        let kept =
            std::fs::read(file).and_then(|data| covers::keep(&self.dirs, book.id, &book.path, &data, now() as u64));
        match kept {
            Ok(p) => self.set_cover(book.id, &p.to_string_lossy(), "user"),
            Err(e) => {
                log::error!("cannot use a cover: {e}");
                self.toast("That image could not be read");
                return false;
            }
        }
        true
    }

    /// Details changed by the listener. They win over the tags and survive every scan.
    pub fn edit_details(&self, book: &Book, changed: Vec<(&'static str, String)>) {
        let mut overrides = self.book(book.id).map_or_else(|| book.overrides.clone(), |b| b.overrides);
        overrides.extend(changed.into_iter().map(|(k, v)| (k.to_string(), json!(v))));
        report("the details", self.db.set_overrides(book.id, &overrides));
        if self.player.is_loaded(book.id)
            && let Some(f) = self.book(book.id)
        {
            self.player.edit_book(|b| {
                (b.title, b.author, b.narrator) = (f.title, f.author, f.narrator);
                (b.series, b.series_index, b.year) = (f.series, f.series_index, f.year);
                b.overrides = f.overrides;
            });
            self.events.emit(&Event::Book);
        }
        self.events.emit(&Event::BookUpdated(book.id));
    }

    /// Only after the listener said yes.
    pub fn write_details(self: &Rc<Self>, book: &Book, fields: Vec<(&'static str, String)>) {
        self.change_files(book, fields, None, ("Tags written to files", "Could not write tags"));
    }

    /// Only after the listener said yes.
    pub fn embed_cover(self: &Rc<Self>, book: &Book) {
        let Some(path) = book.cover_path.clone().filter(|p| !p.is_empty()) else { return };
        self.change_files(book, vec![], Some(path), ("Cover embedded into the audio files", "Could not embed cover"));
    }

    fn change_files(
        self: &Rc<Self>,
        book: &Book,
        fields: Vec<(&'static str, String)>,
        cover: Option<String>,
        (good, bad): (&'static str, &'static str),
    ) {
        let (files, single) =
            (book.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(), book.kind == Kind::File);
        let busy = self.busy.clone();
        let work = move || -> Result<(), String> {
            let cover = cover.map(std::fs::read).transpose().map_err(|e| e.to_string())?;
            let cover = cover.map(|d| {
                let mime = covers::image_mime(&d).unwrap_or("image/jpeg").to_string();
                (d, mime)
            });
            for f in files {
                let _busy = busy.0.lock().unwrap_or_else(|e| e.into_inner());
                if busy.1.load(Relaxed) {
                    return Err("Lectern was closed".into());
                }
                let change = Change { fields: &fields, single, cover: cover.as_ref() };
                tags::write(&f, &change).map_err(|e| format!("{}: {e}", lectern_core::text::basename(&f)))?;
            }
            Ok(())
        };
        let (app, hold) = (self.clone(), self.gtk.hold());
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(work).await.unwrap_or_else(|_| Err("something went wrong".into()));
            match done {
                Ok(()) => app.toast(good),
                Err(e) => {
                    log::error!("{bad}: {e}");
                    app.toast(&format!("{bad}: {e}"));
                }
            }
            drop(hold);
        });
    }

    /// When the app is closed: finish the file at hand, and leave the others.
    pub(super) fn finish_writing(&self) {
        self.busy.1.store(true, Relaxed);
        drop(self.busy.0.lock());
    }

    pub fn offers_to_embed(&self) -> bool {
        truthy(&self.setting("cover_embed"))
    }
}
