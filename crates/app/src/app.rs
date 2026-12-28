//! The app itself: brings library, player, timer and window together and keeps the listener's data.
use crate::events::{Event, Events};
use crate::platform::{MediaKeys, ScreenControl, StayAwake};
use crate::player::Player;
use crate::sleep::SleepTimer;
use crate::ui::window::MainWindow;
use crate::watcher::Watcher;
use adw::prelude::*;
use gtk::{gio, glib};
use lectern_core::consts::{APP_ID, APP_NAME, Dirs, SCAN_VERSION, VERSION};
use lectern_core::covers;
use lectern_core::db::{Database, now, today};
use lectern_core::drives::realpath;
use lectern_core::effects::EffectSettings;
use lectern_core::jumps::{JumpLogic, write_log};
use lectern_core::models::Book;
use lectern_core::pyjson::truthy;
use lectern_core::scanner::{Scanner, Stats};
use lectern_core::text::format_time;
use lectern_core::themes;
use serde_json::{Value, json};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Error = Box<dyn std::error::Error>;

pub struct Lectern {
    pub gtk: adw::Application,
    pub events: Rc<Events>,
    pub db: Arc<Database>,
    pub dirs: Dirs,
    pub player: Rc<Player>,
    pub sleep: SleepTimer,
    pub screen: Rc<ScreenControl>,
    media_keys: OnceCell<MediaKeys>,
    awake: StayAwake,
    scanner: Arc<Scanner>,
    watcher: OnceCell<Rc<Watcher>>,
    /// Some while a scan runs; true if another one was asked for.
    scanning: Cell<Option<bool>>,
    window: RefCell<Option<Rc<MainWindow>>>,
    settings: RefCell<HashMap<String, Value>>,
    theme: gtk::CssProvider,
    /// Time of day when the loaded book was last heard.
    paused_at: Cell<Option<f64>>,
    was_playing: Cell<bool>,
    /// Up to when listening is in the statistics.
    counted: Cell<Option<Instant>>,
    /// Keeps the app alive while the window is hidden.
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    undo: Cell<Option<(i64, f64)>>,
    last_bookmark: Cell<Option<i64>>,
    played_since_load: Cell<bool>,
    jumps: RefCell<JumpLogic>,
    zero: Instant,
    timers: RefCell<Vec<glib::SourceId>>,
}

fn report(what: &str, result: Result<(), impl std::fmt::Display>) {
    if let Err(e) = result {
        log::error!("cannot save {what}: {e}");
    }
}

impl Lectern {
    fn new(gtk: &adw::Application) -> Result<Rc<Self>, Error> {
        let dirs = Dirs::from_env();
        dirs.create()?;
        let db = Database::open(&dirs.db())
            .map_err(|e| format!("The library file {} can't be used: {e}", dirs.db().display()))?;
        let events = Rc::new(Events::default());
        let player = Player::new(events.clone())?;
        let app = Rc::new_cyclic(|me: &Weak<Self>| Self {
            gtk: gtk.clone(),
            events,
            db: Arc::new(db),
            scanner: Arc::new(Scanner::new(dirs.clone())),
            dirs,
            player,
            sleep: SleepTimer::new(me.clone()),
            screen: Rc::default(),
            media_keys: OnceCell::new(),
            awake: StayAwake::default(),
            watcher: OnceCell::new(),
            scanning: Cell::new(None),
            window: RefCell::default(),
            settings: RefCell::default(),
            theme: gtk::CssProvider::new(),
            paused_at: Cell::new(None),
            was_playing: Cell::new(false),
            counted: Cell::new(None),
            hold: RefCell::default(),
            undo: Cell::new(None),
            last_bookmark: Cell::new(None),
            played_since_load: Cell::new(false),
            jumps: RefCell::default(),
            zero: Instant::now(),
            timers: RefCell::default(),
        });
        app.player.set_rate(app.number("rate"));
        app.player.fx.set_skip_silence(app.flag("skip_silence"));
        let me = Rc::downgrade(&app);
        app.events.connect(move |e| {
            if let Some(app) = me.upgrade() {
                app.on_event(e);
            }
        });
        let _ = app.media_keys.set(MediaKeys::new(Rc::downgrade(&app)));
        let me = Rc::downgrade(&app);
        let _ = app.watcher.set(Watcher::new(move || {
            if let Some(app) = me.upgrade() {
                app.scan(false);
            }
        }));
        app.every(1, Self::catch_jumps);
        // after a crash at most three seconds are lost
        app.every(3, |app| {
            if app.player.playing() {
                app.save_progress();
                app.count_listening();
            }
        });
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &app.theme, gtk::STYLE_PROVIDER_PRIORITY_USER);
        }
        app.apply_theme();
        app.add_actions();
        #[cfg(unix)]
        for signal in [15, 2, 1] {
            // logout, a system shutdown or Ctrl+C: quit in order, so the place is saved
            let gtk = gtk.clone();
            glib_unix::unix_signal_add_local(signal, move || {
                log::info!("received signal {signal}, saving and quitting");
                gtk.quit();
                glib::ControlFlow::Break
            });
        }
        Ok(app)
    }

    fn every(self: &Rc<Self>, seconds: u32, f: impl Fn(&Self) + 'static) {
        let me = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local(seconds, move || {
            if let Some(app) = me.upgrade() {
                f(&app);
            }
            glib::ControlFlow::Continue
        });
        self.timers.borrow_mut().push(id);
    }

    fn on_event(self: &Rc<Self>, event: &Event) {
        match event {
            Event::State => {
                self.sleep.on_state(self);
                self.on_state();
            }
            Event::Seeked(_) => {
                if !self.player.playing() {
                    self.save_progress();
                }
                self.jumps.borrow_mut().seeked(self.zero.elapsed().as_secs_f64());
            }
            Event::Book => self.jumps.borrow_mut().reset(),
            Event::BookFinished => {
                if let Some(b) = self.player.book() {
                    report("the place", self.db.save_progress(b.id, b.duration, Some(true), true));
                    self.events.emit(&Event::BookUpdated(b.id));
                    self.toast(&format!("Finished “{}”", b.title));
                }
            }
            Event::PlaybackError(e) => self.toast(&format!("Playback error: {e}")),
            Event::SleepExpired => {
                self.toast("Sleep timer ended — sweet dreams");
                if self.flag("sleep_end_screen_off") {
                    self.screen.turn_off();
                }
            }
            Event::SleepEndedByPause => self.toast("Sleep timer off"),
            Event::ScanFinished(stats) => self.on_scan_finished(stats),
            _ => {}
        }
        if let Some(keys) = self.media_keys.get() {
            keys.on_event(self, event);
        }
    }

    fn add_actions(self: &Rc<Self>) {
        let add = |name: &str, keys: &[&str], f: fn(&Rc<Self>)| {
            let action = gio::SimpleAction::new(name, None);
            let me = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(app) = me.upgrade() {
                    f(&app);
                }
            });
            self.gtk.add_action(&action);
            if !keys.is_empty() {
                self.gtk.set_accels_for_action(&format!("app.{name}"), keys);
            }
            action
        };
        add("quit", &["<Control>q"], |a| a.gtk.quit());
        add("preferences", &["<Control>comma"], |a| a.with_window(MainWindow::show_preferences));
        add("about", &[], |a| a.with_window(MainWindow::show_about));
        add("shortcuts", &["<Control>question"], |a| a.with_window(MainWindow::show_shortcuts));
        add("sleep-timer", &["<Control>t"], |a| a.with_window(MainWindow::show_sleep_timer));
        add("sleep-extend", &[], |a| a.sleep.extend());
        add("sleep-cancel", &[], |a| a.sleep.cancel());
        add("rescan", &["<Control>r", "F5"], |a| a.rescan());
        add("add-folder", &[], |a| a.with_window(|w| w.choose_folder(|| {})));
        add("play-pause", &[], |a| a.toggle());
        add("screen-off", &["<Control>b"], |a| a.screen.turn_off()).set_enabled(self.screen.available());
        add("resume-last", &[], |a| a.resume_last());
        add("add-bookmark", &["<Control>d"], |a| a.add_bookmark());
        add("undo-jump", &["<Control>z"], |a| a.undo_jump());
        add("stats", &[], |a| a.with_window(MainWindow::show_stats));
        add("bookmark-note", &[], |a| {
            if let Some(id) = a.last_bookmark.get() {
                a.with_window(|w| crate::ui::bookmarks::edit_note(&w.app, &w.window, id, ""));
            }
        });
        add("show-window", &[], |a| a.gtk.activate());
    }

    pub fn window(&self) -> Option<Rc<MainWindow>> {
        self.window.borrow().clone()
    }

    fn with_window(&self, f: impl FnOnce(&Rc<MainWindow>)) {
        if let Some(w) = self.window() {
            f(&w);
        }
    }

    pub fn toast(&self, text: &str) {
        self.with_window(|w| w.toast(text, None));
    }

    fn activate(self: &Rc<Self>) {
        if self.window.borrow().is_none() {
            let window = MainWindow::new(self);
            self.window.replace(Some(window));
            if let Some(b) = self.last_book() {
                self.play_book(&b, None, false);
            }
            let folders = self.folders();
            if !folders.is_empty() {
                self.watch(&folders);
                // read every book again after the rules for scanning have changed
                self.scan(self.setting("scan_version") != json!(SCAN_VERSION));
            }
            self.set_setting("scan_version", json!(SCAN_VERSION));
        }
        self.hold.take(); // back from playing in the background
        self.with_window(|w| w.window.present());
    }

    /// Open With: play the book a file or folder belongs to. It is imported if needed.
    fn open(self: &Rc<Self>, files: &[gio::File]) {
        self.activate();
        let Some(path) = files.first().and_then(|f| f.path()) else { return };
        let (db, scanner, app) = (self.db.clone(), self.scanner.clone(), self.clone());
        glib::spawn_future_local(async move {
            let find = move || {
                let id = scanner.open_book(&db, &path.to_string_lossy()).map_err(|e| e.to_string())?;
                id.map(|i| db.book(i)).transpose().map(Option::flatten).map_err(|e| e.to_string())
            };
            match gio::spawn_blocking(find).await {
                Ok(Ok(Some(book))) => {
                    if app.player.book().is_some_and(|b| b.id == book.id && b.path != book.path) {
                        app.follow_files(&book); // known, but moved since the last scan
                    }
                    app.events.emit(&Event::Library);
                    app.play_book(&book, None, true);
                    app.with_window(|w| w.open_now_playing());
                }
                Ok(Ok(None)) => app.toast("Lectern can't play that file"),
                Ok(Err(e)) => app.toast(&format!("Could not open: {e}")),
                Err(_) => app.toast("Could not open that file"),
            }
        });
    }

    fn shutdown(&self) {
        for id in self.timers.take() {
            id.remove();
        }
        self.count_listening();
        self.save_progress();
        self.awake.set(false);
        if let Some(keys) = self.media_keys.get() {
            keys.close();
        }
        self.screen.restore_now();
        self.player.shutdown();
        self.events.clear();
        self.window.take();
    }

    /// Window closed while playing: hide it and go on.
    pub fn keep_playing_in_background(&self) {
        if self.hold.borrow().is_some() {
            return;
        }
        self.hold.replace(Some(self.gtk.hold()));
        if !self.flag("background_hint_shown") {
            self.set_setting("background_hint_shown", json!(true));
            let note = gio::Notification::new("Lectern keeps playing");
            note.set_body(Some(
                "Use your media keys or the media controls to pause. Open Lectern again to bring the window back, or \
                 quit it from its menu.",
            ));
            self.gtk.send_notification(Some("background"), &note);
        }
    }

    // -------------------------------------------------------------- settings
    pub fn setting(&self, key: &str) -> Value {
        if let Some(v) = self.settings.borrow().get(key) {
            return v.clone();
        }
        let v = self.db.setting(key);
        self.settings.borrow_mut().insert(key.into(), v.clone());
        v
    }

    pub fn set_setting(&self, key: &str, value: Value) {
        report(key, self.db.set_setting(key, &value));
        self.settings.borrow_mut().insert(key.into(), value);
    }

    pub fn flag(&self, key: &str) -> bool {
        truthy(&self.setting(key))
    }

    pub fn number(&self, key: &str) -> f64 {
        let default = || lectern_core::db::default_setting(key).as_f64().unwrap_or(0.0);
        self.setting(key).as_f64().unwrap_or_else(default)
    }

    pub fn text(&self, key: &str) -> String {
        self.setting(key).as_str().unwrap_or("").into()
    }

    /// Seconds the sleep timer fades out.
    pub fn sleep_fade(&self) -> f64 {
        if self.flag("sleep_fade") { self.number("sleep_fade_seconds") } else { 0.0 }
    }

    /// "system" follows the desktop's light or dark and its accent colour, the others are fixed.
    fn apply_theme(&self) {
        let style = adw::StyleManager::default();
        match themes::by_id(&self.text("theme")) {
            None => {
                self.theme.load_from_string("");
                style.set_color_scheme(adw::ColorScheme::Default);
            }
            Some(p) => {
                self.theme.load_from_string(&themes::css_for(p));
                style.set_color_scheme(if p.light {
                    adw::ColorScheme::ForceLight
                } else {
                    adw::ColorScheme::ForceDark
                });
            }
        }
    }

    pub fn set_theme(&self, id: &str) {
        self.set_setting("theme", json!(id));
        self.apply_theme();
    }

    // --------------------------------------------------------------- library
    pub fn folders(&self) -> Vec<String> {
        self.db.folders().unwrap_or_else(|e| {
            log::error!("cannot read the library folders: {e}");
            vec![]
        })
    }

    pub fn books(&self) -> Vec<Book> {
        self.db.all_books().unwrap_or_else(|e| {
            log::error!("cannot read the library: {e}");
            vec![]
        })
    }

    pub fn book(&self, id: i64) -> Option<Book> {
        self.db.book(id).unwrap_or_else(|e| {
            log::error!("cannot read book {id}: {e}");
            None
        })
    }

    pub fn scanning(&self) -> bool {
        self.scanning.get().is_some()
    }

    fn watch(&self, folders: &[String]) {
        if let Some(w) = self.watcher.get() {
            w.watch(folders);
        }
    }

    pub fn add_folder(self: &Rc<Self>, path: &std::path::Path) {
        report("the folder", self.db.add_folder(&realpath(&path.to_string_lossy())));
        self.set_setting("onboarded", json!(true));
        self.watch(&self.folders());
        self.scan(false);
    }

    pub fn remove_folder(self: &Rc<Self>, path: &str) {
        let inside = |b: Rc<Book>| b.path != path && lectern_core::drives::inside(&b.path, path);
        if self.player.book().is_some_and(inside) {
            self.save_progress();
            self.player.unload();
        }
        report("the folders", self.db.remove_folder(path));
        let folders = self.folders();
        self.watch(&folders);
        if !folders.is_empty() {
            self.scan(false); // another folder may have the same books: they take over the place
        }
        self.events.emit(&Event::Library);
    }

    pub fn rescan(self: &Rc<Self>) {
        if self.folders().is_empty() {
            self.toast("Add a library folder first");
        } else {
            self.scan(true);
        }
    }

    pub fn scan(self: &Rc<Self>, full: bool) {
        if self.scanning() {
            self.scanning.set(Some(true));
            return;
        }
        self.scanning.set(Some(false));
        self.events.emit(&Event::ScanStarted);
        let (send, receive) = async_channel::unbounded();
        let (db, scanner, app) = (self.db.clone(), self.scanner.clone(), self.clone());
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                scanner.scan(&db, full, &|done, total| {
                    // about a hundred steps, not one for every book
                    if done == total || done % (total / 100).max(1) == 0 {
                        let _ = send.send_blocking((done, total));
                    }
                })
            });
            while let Ok((done, total)) = receive.recv().await {
                app.events.emit(&Event::ScanProgress(done, total));
            }
            let stats = work.await.unwrap_or_else(|_| Stats { errors: 1, ..Stats::default() });
            let again = app.scanning.take() == Some(true);
            app.events.emit(&Event::ScanFinished(stats));
            if again {
                app.scan(false);
            }
        });
    }

    fn on_scan_finished(&self, stats: &Stats) {
        self.watch(&self.folders());
        if let Some(playing) = self.player.book() {
            match self.book(playing.id) {
                None => self.player.unload(),
                // the open file plays on, the next one is looked up in the new place
                Some(fresh) if fresh.path != playing.path => self.follow_files(&fresh),
                Some(fresh) if fresh.tracks == playing.tracks && fresh.chapters != playing.chapters => {
                    // a chapters file was added, changed or removed: same audio, other chapters
                    self.player.edit_book(|b| (b.chapters, b.cover_path) = (fresh.chapters, fresh.cover_path));
                    self.sleep.chapters_replaced();
                    self.events.emit(&Event::Book);
                }
                Some(fresh) if fresh.cover_path != playing.cover_path => {
                    self.player.edit_book(|b| b.cover_path = fresh.cover_path);
                    self.events.emit(&Event::Book);
                }
                Some(_) => {}
            }
        }
        self.events.emit(&Event::Library);
        match stats.added.len() {
            0 => {}
            1 => self.toast("Added 1 book to your library"),
            n => self.toast(&format!("Added {n} books to your library")),
        }
    }

    fn follow_files(&self, fresh: &Book) {
        self.player.edit_book(|b| {
            b.path.clone_from(&fresh.path);
            b.kind = fresh.kind;
            b.tracks.clone_from(&fresh.tracks);
            b.cover_path.clone_from(&fresh.cover_path);
        });
        self.events.emit(&Event::Book);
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

    /// Use the picture in this file as the book's cover.
    pub fn choose_cover(&self, book: &Book, file: &std::path::Path) {
        let kept = std::fs::read(file).and_then(|data| covers::keep(&self.dirs, &book.path, &data, now() as u64));
        let path = match kept {
            Ok(p) => p.to_string_lossy().into_owned(),
            Err(e) => {
                log::error!("cannot use a cover: {e}");
                self.toast("That image could not be read");
                return;
            }
        };
        crate::ui::cover::forget(&path);
        report("the cover", self.db.set_cover(book.id, Some(&path), Some("user")));
        if self.player.is_loaded(book.id) {
            self.player.edit_book(|b| b.cover_path = Some(path));
            self.events.emit(&Event::Book);
        }
        self.events.emit(&Event::BookUpdated(book.id));
    }

    pub fn mark_finished(&self, book: &Book, finished: bool) {
        if self.player.is_loaded(book.id) {
            if finished {
                self.player.pause();
            }
            self.player.seek(if finished { (book.duration - 1.0).max(0.0) } else { 0.0 });
        }
        let pos = if finished { book.duration } else { 0.0 };
        report("the place", self.db.save_progress(book.id, pos, Some(finished), false));
        self.events.emit(&Event::BookUpdated(book.id));
    }

    pub fn reset_progress(&self, book: &Book) {
        if self.player.is_loaded(book.id) {
            self.player.pause();
            self.player.seek(0.0);
        }
        report("the place", self.db.save_progress(book.id, 0.0, Some(false), false));
        self.events.emit(&Event::BookUpdated(book.id));
    }

    // -------------------------------------------------------------- playback
    /// The effects for a book as stored, and whether they are its own.
    fn stored_effects(&self, book: Option<&Book>) -> (Value, bool) {
        match book.and_then(|b| b.audio.as_ref()).filter(|a| truthy(a)) {
            Some(a) => (a.clone(), true),
            None => (self.setting("audio_global"), false),
        }
    }

    pub fn effects_for(&self, book: Option<&Book>) -> (EffectSettings, bool) {
        let (stored, own) = self.stored_effects(book);
        (EffectSettings::from_json(&stored), own)
    }

    pub fn set_effects(&self, s: &EffectSettings, per_book: bool) {
        let book = self.player.book();
        let (old, own) = self.stored_effects(book.as_deref());
        match book {
            Some(b) if per_book => {
                let new = s.to_json(if own { &old } else { &Value::Null });
                report("the effects", self.db.set_audio(b.id, Some(&new)));
                self.player.edit_book(|b| b.audio = Some(new));
            }
            book => {
                if let Some(b) = book.filter(|_| own) {
                    report("the effects", self.db.set_audio(b.id, None));
                    self.player.edit_book(|b| b.audio = None);
                }
                self.set_setting("audio_global", s.to_json(&self.setting("audio_global")));
            }
        }
        self.player.set_effects(s);
    }

    pub fn set_skip_silence(&self, on: bool) {
        self.set_setting("skip_silence", json!(on));
        self.player.fx.set_skip_silence(on);
    }

    /// Every book keeps its speed; the last one used is the default for new books.
    pub fn set_rate(&self, rate: f64) {
        self.player.set_rate(rate);
        let rate = self.player.rate();
        self.set_setting("rate", json!(rate));
        if let Some(b) = self.player.book() {
            self.player.edit_book(|b| b.rate = Some(rate));
            report("the speed", self.db.set_rate(b.id, rate));
        }
    }

    pub fn play_book(&self, book: &Book, position: Option<f64>, play: bool) {
        let p = &self.player;
        if p.is_loaded(book.id) {
            if let Some(pos) = position {
                p.seek(pos);
            }
            if play {
                p.play();
            }
            return;
        }
        if p.playing() {
            p.pause(); // saves the place in the book before
        } else {
            self.save_progress();
        }
        let mut fresh = self.book(book.id).unwrap_or_else(|| book.clone());
        if fresh.finished && position.is_none() {
            fresh.position = 0.0;
            fresh.finished = false;
            report("the place", self.db.save_progress(fresh.id, 0.0, Some(false), false));
        }
        let (id, rate) = (fresh.id, fresh.rate.filter(|r| *r != 0.0).unwrap_or_else(|| self.number("rate")));
        let effects = self.effects_for(Some(&fresh)).0;
        let start = position.unwrap_or(fresh.position);
        let heard = Some(fresh.last_played).filter(|t| *t > 0.0);
        p.load(fresh, start);
        self.played_since_load.set(false);
        self.paused_at.set(heard);
        p.set_effects(&effects);
        p.set_rate(rate);
        self.set_setting("last_book", json!(id));
        if play {
            p.play();
        }
    }

    fn last_book(&self) -> Option<Book> {
        self.setting("last_book").as_i64().and_then(|id| self.book(id))
    }

    pub fn toggle(&self) {
        if self.player.book().is_some() { self.player.toggle() } else { self.resume_last() }
    }

    pub fn resume_last(&self) {
        if let Some(b) = self.last_book() {
            self.play_book(&b, None, true);
        }
    }

    fn on_state(&self) {
        let playing = self.player.playing();
        self.awake.set(playing);
        self.count_listening();
        if playing && !self.was_playing.get() {
            self.played_since_load.set(true);
            self.go_back_after_a_break();
            self.paused_at.set(None);
        } else if !playing && self.was_playing.get() {
            self.paused_at.set(Some(now()));
            self.save_progress();
        }
        self.was_playing.set(playing);
    }

    fn go_back_after_a_break(&self) {
        let Some(paused) = self.paused_at.get().filter(|_| self.flag("rewind_on_resume")) else { return };
        let away = now() - paused;
        if away >= self.number("rewind_after_minutes") * 60.0 && self.player.position() > 1.0 {
            let seconds = self.number("rewind_seconds");
            log::info!("resuming after {:.0} min: rewinding {seconds:.0} s", away / 60.0);
            self.player.skip(-seconds);
        }
    }

    pub fn save_progress(&self) {
        let Some(b) = self.player.book() else { return };
        let pos = self.player.position();
        self.player.edit_book(|b| b.position = pos);
        // a book that was only loaded doesn't become the last one played
        report("the place", self.db.save_progress(b.id, pos, None, self.played_since_load.get()));
    }

    /// Add the time since the last call to today's statistics.
    fn count_listening(&self) {
        let since = self.counted.replace(self.player.playing().then(Instant::now)).map(|t| t.elapsed());
        if let (Some(time), Some(b)) = (since, self.player.book())
            && time < Duration::from_secs(600)
            && !time.is_zero()
        {
            report("the listening time", self.db.add_listening(b.id, time.as_secs_f64(), &today()));
        }
    }

    // ----------------------------------------------------- jumps, bookmarks
    /// A jump the listener wanted: to a chapter, a bookmark or along the slider. It can be undone.
    pub fn jump_to(&self, position: f64, label: &str) {
        let Some(b) = self.player.book() else { return };
        let before = self.player.position();
        self.player.seek(position);
        if (position - before).abs() >= 60.0 {
            self.undo.set(Some((b.id, before)));
            self.with_window(|w| w.toast(&format!("Jumped to {label}"), Some(("Undo", "app.undo-jump"))));
        }
    }

    fn catch_jumps(&self) {
        let Some(b) = self.player.book() else { return };
        let before = self.jumps.borrow().prev.map(|p| p.1);
        let slack = if self.flag("skip_silence") { 20.0 } else { 0.0 }; // it runs ahead on purpose
        let (now, pos) = (self.zero.elapsed().as_secs_f64(), self.player.position());
        let jump = self.jumps.borrow_mut().sample(now, pos, self.player.playing(), self.player.rate(), slack);
        if let (Some(jump), Some(before)) = (jump, before) {
            let line = format!("unexpected jump {jump:+.1} s in {}: {before:.1} -> {pos:.1}", b.title);
            write_log(&self.dirs.state.join("jumps.log"), &line);
            log::warn!("position jumped {jump:+.1} s on its own");
            if jump > 0.0 {
                self.undo.set(Some((b.id, before)));
                let text = format!("Skipped ahead {}", format_time(jump, false));
                self.with_window(|w| w.toast(&text, Some(("Undo", "app.undo-jump"))));
            }
        }
    }

    fn undo_jump(&self) {
        if let Some((id, pos)) = self.undo.get()
            && self.player.is_loaded(id)
        {
            self.undo.set(None);
            self.player.seek(pos);
        }
    }

    pub fn add_bookmark(&self) {
        let Some(b) = self.player.book() else { return };
        let pos = self.player.position();
        match self.db.add_bookmark(b.id, pos, "") {
            Ok(id) => {
                self.last_bookmark.set(Some(id));
                let text = format!("Bookmark added at {}", format_time(pos, b.duration >= 3600.0));
                self.with_window(|w| w.toast(&text, Some(("Add Note", "app.bookmark-note"))));
                self.events.emit(&Event::Bookmarks(b.id));
            }
            Err(e) => {
                log::error!("cannot save a bookmark: {e}");
                self.toast("The bookmark could not be saved");
            }
        }
    }
}

/// A window that says why Lectern can't start. Nothing is written in that case.
fn show_problem(gtk: &adw::Application, text: &str) {
    let page = adw::StatusPage::builder().icon_name("dialog-warning-symbolic").title("Lectern Can't Start").build();
    page.set_description(Some(&glib::markup_escape_text(text)));
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let window = adw::ApplicationWindow::builder().application(gtk).title(APP_NAME).content(&view);
    window.default_width(520).default_height(420).build().present();
}

/// The application, not running yet, and what will be in it once it does.
pub fn application() -> (adw::Application, Rc<OnceCell<Rc<Lectern>>>) {
    let mut flags = gio::ApplicationFlags::HANDLES_OPEN;
    if ["LECTERN_SCREENSHOT", "LECTERN_NON_UNIQUE"].iter().any(|v| std::env::var_os(v).is_some()) {
        flags |= gio::ApplicationFlags::NON_UNIQUE; // must not talk to a running Lectern
    }
    let gtk = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    let state: Rc<OnceCell<Rc<Lectern>>> = Rc::default();
    let start = {
        let state = state.clone();
        move |gtk: &adw::Application| -> Option<Rc<Lectern>> {
            if state.get().is_none() {
                match Lectern::new(gtk) {
                    Ok(app) => drop(state.set(app)),
                    Err(e) => {
                        log::error!("cannot start: {e}");
                        show_problem(gtk, &e.to_string());
                    }
                }
            }
            state.get().cloned()
        }
    };
    let s = start.clone();
    gtk.connect_activate(move |gtk| {
        if let Some(app) = s(gtk) {
            app.activate();
        }
    });
    gtk.connect_open(move |gtk, files, _| {
        if let Some(app) = start(gtk) {
            app.open(files);
        }
    });
    let s = state.clone();
    gtk.connect_shutdown(move |_| {
        if let Some(app) = s.get() {
            app.shutdown();
        }
    });
    (gtk, state)
}

pub fn run() -> glib::ExitCode {
    crate::logging::set_up(&Dirs::from_env().state);
    log::info!("starting {APP_NAME} {VERSION} (pid {})", std::process::id());
    glib::set_application_name(APP_NAME);
    crate::load_resources();
    application().0.run()
}
