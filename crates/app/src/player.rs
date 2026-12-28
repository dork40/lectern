//! Plays books. A book is one timeline over one or more files; all places are seconds into the book. The speed, with
//! natural pitch, is kept across seeks and files.
use crate::audiofx::EffectsChain;
use crate::events::{Event, Events};
use gst::prelude::*;
use gtk::glib;
use lectern_core::effects::EffectSettings;
use lectern_core::models::{Book, Chapter};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the streaming thread needs to go on with the next file without a gap.
#[derive(Default)]
struct Queue {
    /// Number and address of the file after the one playing.
    next: Option<(usize, String)>,
    /// Handed over to GStreamer already.
    queued: Option<usize>,
}

pub struct Player {
    me: Weak<Self>,
    pipeline: gst::Element,
    pub fx: EffectsChain,
    events: Rc<Events>,
    book: RefCell<Option<Rc<Book>>>,
    track: Cell<usize>,
    /// Place in the file to go to once it is open.
    pending: Cell<Option<f64>>,
    playing: Cell<bool>,
    rate: Cell<f64>,
    last: Cell<f64>,
    chapter: Cell<Option<usize>>,
    at_end: Cell<bool>,
    /// The file couldn't be opened or read on.
    failed: Cell<bool>,
    tick: RefCell<Option<glib::SourceId>>,
    queue: Arc<Mutex<Queue>>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
}

type Error = Box<dyn std::error::Error>;

fn uri(path: &str) -> String {
    glib::filename_to_uri(path, None).map(Into::into).unwrap_or_default()
}

impl Player {
    pub fn new(events: Rc<Events>) -> Result<Rc<Self>, Error> {
        gst::init()?;
        let pipeline = gst::ElementFactory::make("playbin").name("lectern-player").build()?;
        pipeline.set_property_from_str("flags", "soft-volume+audio");
        if let Ok(none) = gst::ElementFactory::make("fakesink").build() {
            pipeline.set_property("video-sink", none);
        }
        if let Ok(sink) = std::env::var("LECTERN_AUDIO_SINK") {
            pipeline.set_property("audio-sink", gst::parse::bin_from_description(&sink, true)?);
        }
        let fx = EffectsChain::new(None)?;
        pipeline.set_property("audio-filter", &fx.bin);
        let queue = Arc::new(Mutex::new(Queue::default()));
        let q = queue.clone();
        // called on a streaming thread; setting the address there is what playbin wants
        pipeline.connect("about-to-finish", false, move |args| {
            let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
            if let (Some((i, uri)), Some(Ok(p))) = (q.next.take(), args.first().map(|v| v.get::<gst::Element>())) {
                q.queued = Some(i);
                drop(q);
                p.set_property("uri", uri);
            }
            None
        });
        let player = Rc::new_cyclic(|me| Self {
            me: me.clone(),
            pipeline,
            fx,
            events,
            book: RefCell::default(),
            track: Cell::new(0),
            pending: Cell::new(None),
            playing: Cell::new(false),
            rate: Cell::new(1.0),
            last: Cell::new(0.0),
            chapter: Cell::new(None),
            at_end: Cell::new(false),
            failed: Cell::new(false),
            tick: RefCell::default(),
            queue,
            watch: RefCell::default(),
        });
        let weak = Rc::downgrade(&player);
        let bus = player.pipeline.bus().ok_or("no message bus")?;
        player.watch.replace(Some(bus.add_watch_local(move |_, m| {
            if let Some(p) = weak.upgrade() {
                p.on_message(m);
            }
            glib::ControlFlow::Continue
        })?));
        Ok(player)
    }

    // ----------------------------------------------------------------- state
    pub fn book(&self) -> Option<Rc<Book>> {
        self.book.borrow().clone()
    }

    pub fn is_loaded(&self, id: i64) -> bool {
        self.book.borrow().as_ref().is_some_and(|b| b.id == id)
    }

    /// Change what is known about the loaded book.
    pub fn edit_book(&self, change: impl FnOnce(&mut Book)) {
        if let Some(b) = self.book.borrow_mut().as_mut() {
            change(Rc::make_mut(b));
        }
        self.note_next();
    }

    pub fn playing(&self) -> bool {
        self.playing.get()
    }

    pub fn rate(&self) -> f64 {
        self.rate.get()
    }

    pub fn duration(&self) -> f64 {
        self.book.borrow().as_ref().map_or(0.0, |b| b.duration)
    }

    pub fn volume(&self) -> f64 {
        self.pipeline.property("volume")
    }

    pub fn set_volume(&self, v: f64) {
        self.pipeline.set_property("volume", v.clamp(0.0, 1.0));
    }

    fn offset(&self) -> f64 {
        self.book.borrow().as_ref().and_then(|b| b.tracks.get(self.track.get()).map(|t| t.offset)).unwrap_or(0.0)
    }

    pub fn position(&self) -> f64 {
        if self.book.borrow().is_none() {
            return 0.0;
        }
        if let Some(p) = self.pending.get() {
            return self.offset() + p;
        }
        if self.at_end.get() {
            return self.duration();
        }
        if let Some(p) = self.pipeline.query_position::<gst::ClockTime>() {
            self.last.set(self.offset() + p.nseconds() as f64 / 1e9);
        }
        self.last.get()
    }

    pub fn chapter_index(&self) -> Option<usize> {
        let pos = self.position();
        self.book.borrow().as_ref().and_then(|b| b.chapter_index(pos))
    }

    pub fn chapter(&self) -> Option<Chapter> {
        let i = self.chapter_index()?;
        self.book.borrow().as_ref().and_then(|b| b.chapters.get(i).cloned())
    }

    // --------------------------------------------------------------- control
    pub fn load(&self, book: Book, position: f64) {
        self.set_state(gst::State::Null);
        self.playing.set(false);
        self.at_end.set(false);
        self.chapter.set(None);
        let position = position.clamp(0.0, (book.duration - 1.0).max(0.0));
        let (track, local) = book.locate(position);
        self.last.set(position);
        self.book.replace(Some(Rc::new(book)));
        self.open_track(track, local);
        self.events.emit(&Event::Book);
        self.update_tick();
        self.events.emit(&Event::State);
    }

    pub fn unload(&self) {
        self.set_state(gst::State::Null);
        self.book.replace(None);
        self.playing.set(false);
        self.pending.set(None);
        self.note_next();
        self.update_tick();
        self.events.emit(&Event::Book);
        self.events.emit(&Event::State);
    }

    pub fn play(&self) {
        if self.book.borrow().is_none() {
            return;
        }
        if self.at_end.get() {
            self.seek(0.0);
        }
        self.playing.set(true);
        if self.failed.get() {
            // the file may be back, or in another place now
            self.open_track(self.track.get(), self.pending.get().unwrap_or(0.0));
        } else if self.pending.get().is_none() {
            self.set_state(gst::State::Playing);
        }
        self.update_tick();
        self.events.emit(&Event::State);
    }

    pub fn pause(&self) {
        if self.book.borrow().is_none() {
            return;
        }
        self.playing.set(false);
        self.set_state(gst::State::Paused);
        self.update_tick();
        self.events.emit(&Event::State);
        self.events.emit(&Event::Position(self.position()));
    }

    pub fn toggle(&self) {
        if self.playing.get() { self.pause() } else { self.play() }
    }

    pub fn seek(&self, pos: f64) {
        let Some(book) = self.book() else { return };
        let pos = pos.min(book.duration - 0.25).max(0.0);
        self.at_end.set(false);
        let (track, local) = book.locate(pos);
        let queued = self.queue().queued.is_some();
        if track != self.track.get() || queued {
            // with the next file handed over already, only opening again is exact
            self.open_track(track, local);
        } else if self.pending.get().is_some() {
            self.pending.set(Some(local));
        } else {
            self.do_seek(local);
        }
        self.last.set(pos);
        self.events.emit(&Event::Seeked(pos));
        self.events.emit(&Event::Position(pos));
        self.check_chapter(pos);
    }

    pub fn skip(&self, seconds: f64) {
        self.seek(self.position() + seconds);
    }

    pub fn next_chapter(&self) {
        let (Some(b), Some(i)) = (self.book(), self.chapter_index()) else { return };
        if let Some(c) = b.chapters.get(i + 1) {
            self.seek(c.start);
        }
    }

    /// Like a CD player: to the start of the chapter, or to the one before if it has only just begun.
    pub fn previous_chapter(&self) {
        let (Some(b), Some(i)) = (self.book(), self.chapter_index()) else { return };
        let again = self.position() - b.chapters[i].start > 3.0 || i == 0;
        self.seek(b.chapters[if again { i } else { i - 1 }].start);
    }

    pub fn set_rate(&self, rate: f64) {
        let rate = (rate.clamp(0.5, 3.0) * 100.0).round() / 100.0;
        if rate == self.rate.get() || rate.is_nan() {
            return;
        }
        let pos = self.position();
        self.rate.set(rate);
        if self.book.borrow().is_some() && self.pending.get().is_none() && !self.at_end.get() {
            self.do_seek(pos - self.offset());
        }
        self.events.emit(&Event::Rate);
    }

    pub fn set_effects(&self, s: &EffectSettings) {
        self.fx.apply(s);
    }

    pub fn set_fade(&self, v: f64) {
        self.fx.set_fade(v);
    }

    // ------------------------------------------------------------- internals
    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, state: gst::State) {
        // what goes wrong comes as a message
        let _ = self.pipeline.set_state(state);
    }

    /// Tell the streaming thread which file comes next.
    fn note_next(&self) {
        let i = self.track.get() + 1;
        let book = self.book.borrow();
        let next = book.as_ref().filter(|_| self.pending.get().is_none()).and_then(|b| b.tracks.get(i));
        let next = next.map(|t| (i, uri(&t.path)));
        let mut q = self.queue();
        if q.queued.is_none() {
            q.next = next;
        }
    }

    fn open_track(&self, track: usize, local: f64) {
        let Some(path) = self.book.borrow().as_ref().and_then(|b| b.tracks.get(track).map(|t| t.path.clone())) else {
            return;
        };
        self.set_state(gst::State::Ready);
        *self.queue() = Queue::default();
        self.failed.set(false);
        self.track.set(track);
        self.pipeline.set_property("uri", uri(&path));
        self.pending.set(Some(local));
        self.set_state(gst::State::Paused);
    }

    fn do_seek(&self, local: f64) {
        let done = self.pipeline.seek(
            self.rate.get(),
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            gst::ClockTime::from_nseconds((local.max(0.0) * 1e9) as u64),
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        if done.is_err() {
            log::debug!("seek to {local:.2} refused");
        }
    }

    fn on_message(&self, m: &gst::MessageRef) {
        use gst::MessageView;
        match m.view() {
            MessageView::Element(e) => {
                if let Some(s) = e.structure().filter(|s| s.name() == "level") {
                    self.fx.handle_level(s);
                }
            }
            MessageView::AsyncDone(_) => {
                if let Some(local) = self.pending.take() {
                    if local > 0.05 || self.rate.get() != 1.0 {
                        self.do_seek(local);
                    }
                    self.note_next();
                }
                if self.playing.get() {
                    self.set_state(gst::State::Playing);
                }
            }
            MessageView::StreamStart(_) => {
                let queued = self.queue().queued.take();
                if let Some(track) = queued {
                    self.track.set(track);
                    self.last.set(self.offset());
                    self.note_next();
                    if self.rate.get() != 1.0 {
                        self.do_seek(0.0); // a new stream starts at normal speed
                    }
                }
            }
            MessageView::Eos(_) => self.on_end(),
            MessageView::Error(e) => {
                log::error!("playback error: {} ({:?})", e.error(), e.debug());
                self.playing.set(false);
                if self.book.borrow().is_some() {
                    self.failed.set(true);
                    if self.pending.get().is_none() {
                        // stay where the sound stopped
                        self.pending.set(Some((self.last.get() - self.offset()).max(0.0)));
                    }
                }
                self.set_state(gst::State::Paused);
                self.update_tick();
                self.events.emit(&Event::State);
                self.events.emit(&Event::PlaybackError(e.error().message().to_string()));
            }
            MessageView::Warning(w) => log::warn!("gstreamer: {} ({:?})", w.error(), w.debug()),
            _ => {}
        }
    }

    fn on_end(&self) {
        let Some(book) = self.book() else { return };
        if self.track.get() + 1 < book.tracks.len() {
            self.open_track(self.track.get() + 1, 0.0);
            return;
        }
        log::info!("finished book {}", book.id);
        self.playing.set(false);
        self.at_end.set(true);
        self.last.set(book.duration);
        self.set_state(gst::State::Paused);
        self.update_tick();
        self.events.emit(&Event::State);
        self.events.emit(&Event::Position(book.duration));
        self.events.emit(&Event::BookFinished);
    }

    fn update_tick(&self) {
        if !self.playing.get() {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
        } else if self.tick.borrow().is_none() {
            let me = self.me.clone();
            let id = glib::timeout_add_local(Duration::from_millis(250), move || {
                if let Some(p) = me.upgrade() {
                    let pos = p.position();
                    p.events.emit(&Event::Position(pos));
                    p.check_chapter(pos);
                }
                glib::ControlFlow::Continue
            });
            self.tick.replace(Some(id));
        }
    }

    fn check_chapter(&self, pos: f64) {
        let i = self.book.borrow().as_ref().and_then(|b| b.chapter_index(pos));
        if i != self.chapter.get() {
            self.chapter.set(i);
            self.events.emit(&Event::Chapter);
        }
    }

    pub fn shutdown(&self) {
        self.playing.set(false);
        self.update_tick();
        self.watch.take();
        self.set_state(gst::State::Null);
    }
}
