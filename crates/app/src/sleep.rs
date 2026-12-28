//! The sleep timer at work: counts only while the book plays, fades out, then pauses and goes back a little.
use crate::app::Lectern;
use crate::events::Event;
use gtk::glib;
use lectern_core::sleeptimer::{EXTEND_SECONDS, Mode, Rewind, TimerLogic, stop_position};
use std::cell::{Cell, RefCell};
use std::rc::Weak;
use std::time::{Duration, Instant};

pub struct SleepTimer {
    app: Weak<Lectern>,
    logic: RefCell<TimerLogic>,
    zero: Instant,
    source: RefCell<Option<glib::SourceId>>,
    /// Book and place at which the timer was started.
    started_at: Cell<Option<(i64, f64)>>,
}

impl SleepTimer {
    pub fn new(app: Weak<Lectern>) -> Self {
        Self {
            app,
            logic: RefCell::default(),
            zero: Instant::now(),
            source: RefCell::default(),
            started_at: Cell::new(None),
        }
    }

    fn now(&self) -> f64 {
        self.zero.elapsed().as_secs_f64()
    }

    pub fn mode(&self) -> Option<Mode> {
        self.logic.borrow().mode
    }

    pub fn active(&self) -> bool {
        self.mode().is_some()
    }

    fn chapter_left(&self) -> Option<f64> {
        let p = &self.app.upgrade()?.player;
        Some((p.chapter()?.end - p.position()).max(0.0) / p.rate().max(0.01))
    }

    pub fn remaining(&self) -> Option<f64> {
        let left = self.chapter_left();
        self.logic.borrow().remaining(self.now(), left)
    }

    pub fn start_seconds(&self, seconds: i64) {
        let Some(app) = self.app.upgrade() else { return };
        self.logic.borrow_mut().start_duration(self.now(), seconds as f64, app.sleep_fade(), app.player.playing());
        log::info!("sleep timer: {} min {} s", seconds / 60, seconds % 60);
        self.started(&app);
    }

    pub fn start_end_of_chapter(&self) {
        let Some(app) = self.app.upgrade() else { return };
        let chapter = app.player.chapter_index();
        self.logic.borrow_mut().start_end_of_chapter(chapter, app.sleep_fade());
        log::info!("sleep timer: end of chapter");
        self.started(&app);
    }

    /// The loaded book got other chapters: "end of chapter" now means the one playing.
    pub fn chapters_replaced(&self) {
        if let Some(app) = self.app.upgrade()
            && self.mode() == Some(Mode::Chapter)
        {
            self.logic.borrow_mut().chapter = app.player.chapter_index();
        }
    }

    pub fn extend(&self) {
        let Some(app) = self.app.upgrade() else { return };
        let left = self.chapter_left();
        self.logic.borrow_mut().extend(self.now(), EXTEND_SECONDS, left);
        app.player.set_fade(1.0);
        app.events.emit(&Event::Sleep);
        self.tick();
    }

    pub fn cancel(&self) {
        let Some(app) = self.app.upgrade() else { return };
        self.stop();
        self.started_at.set(None);
        app.player.set_fade(1.0);
        app.events.emit(&Event::Sleep);
    }

    fn stop(&self) {
        self.logic.borrow_mut().cancel();
        if let Some(id) = self.source.take() {
            id.remove();
        }
    }

    fn started(&self, app: &Lectern) {
        // kept when the timer is changed or extended
        if let Some(b) = app.player.book()
            && self.started_at.get().is_none_or(|(id, _)| id != b.id)
        {
            self.started_at.set(Some((b.id, app.player.position())));
        }
        if self.source.borrow().is_none() {
            let app = self.app.clone();
            let id = glib::timeout_add_local(Duration::from_millis(250), move || {
                if let Some(a) = app.upgrade() {
                    a.sleep.tick();
                }
                glib::ControlFlow::Continue
            });
            self.source.replace(Some(id));
        }
        app.events.emit(&Event::Sleep);
        self.tick();
    }

    /// Playing or paused. A pause by the listener ends the timer, as on Lectern for Android.
    pub fn on_state(&self, app: &Lectern) {
        if !self.active() {
            return;
        }
        if app.player.playing() {
            self.logic.borrow_mut().resume(self.now());
            app.events.emit(&Event::Sleep);
            return;
        }
        log::info!("sleep timer: ended by pause");
        self.cancel();
        app.events.emit(&Event::SleepEndedByPause);
    }

    fn tick(&self) {
        let Some(app) = self.app.upgrade().filter(|_| self.active()) else { return };
        let (now, left) = (self.now(), self.chapter_left());
        let remaining = self.logic.borrow().remaining(now, left).unwrap_or(0.0);
        if app.player.playing() {
            let chapter = app.player.chapter_index();
            let expired = self.logic.borrow().expired(now, left, chapter);
            if expired {
                self.expire(&app);
                return;
            }
            app.player.set_fade(self.logic.borrow().fade_level(remaining));
        }
        app.events.emit(&Event::SleepTick(remaining));
    }

    fn expire(&self, app: &Lectern) {
        log::info!("sleep timer expired");
        let (mode, chapter) = {
            let l = self.logic.borrow();
            (l.mode, l.chapter)
        };
        self.stop(); // first, so the pause isn't taken for the listener's
        let start = self.started_at.take();
        app.player.pause();
        if let Some(book) = app.player.book() {
            let ended = chapter.filter(|_| mode == Some(Mode::Chapter)).and_then(|c| book.chapters.get(c));
            let seconds = app.number("sleep_rewind_seconds");
            let rewind = if app.flag("sleep_rewind_whole") {
                Rewind::Whole(start.filter(|(id, _)| *id == book.id).map(|(_, p)| p))
            } else {
                Rewind::Seconds(seconds)
            };
            let at = app.player.position();
            let to = stop_position(at, ended, rewind, seconds);
            if to != at {
                app.player.seek(to);
            }
        }
        app.player.set_fade(1.0);
        app.events.emit(&Event::Sleep);
        app.events.emit(&Event::SleepExpired);
    }
}
