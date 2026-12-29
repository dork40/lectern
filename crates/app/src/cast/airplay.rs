//! AirPlay: the player here goes on, and OwnTone brings its finished sound to the device.
use super::Output;
use crate::events::Event;
use crate::player::Player;
use gst::prelude::*;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use lectern_core::cast::owntone::{BUFFERED, Messages, OwnTone, RATE, drain, message, open_pipe, queued};
use lectern_core::models::Book;
use std::cell::{Cell, RefCell};
use std::os::fd::{AsRawFd, OwnedFd};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Between two covers. OwnTone keeps one picture only: a second one too soon leaves the TV asking for a deleted file.
const COVERS_APART: Duration = Duration::from_secs(4);

type Job = Box<dyn FnOnce() + Send>;

/// Does one thing after the other, so that nothing waits in the window.
fn worker(name: &str) -> std::io::Result<Sender<Job>> {
    let (send, receive) = channel::<Job>();
    std::thread::Builder::new().name(name.into()).spawn(move || receive.iter().for_each(|job| job()))?;
    Ok(send)
}

fn jpeg(path: &str) -> Option<Vec<u8>> {
    let picture = Pixbuf::from_file_at_scale(path, 500, 500, true).ok()?;
    picture.save_to_bufferv("jpeg", &[("quality", "88")]).ok()
}

/// Another value for another book, for another cover of the same book, and for a picture that was replaced by one with
/// the same name.
type Cover = (i64, Option<String>, u64);

fn cover(book: &Book) -> Cover {
    (book.id, book.cover_path.clone(), book.cover_path.as_deref().map_or(0, crate::ui::cover::version))
}

#[derive(Default)]
struct Sent {
    /// Book and title the device shows.
    text: Option<(i64, String)>,
    /// The cover OwnTone holds, and since when.
    cover: Option<Cover>,
    cover_at: Option<Instant>,
    /// The cover in the file beside the pipe.
    file: Option<Cover>,
}

pub struct AirPlay {
    me: Weak<Self>,
    name: String,
    speaker: u64,
    owntone: Arc<OwnTone>,
    /// Which run of OwnTone this one belongs to.
    round: u64,
    pipe: OwnedFd,
    messages: Option<Arc<Messages>>,
    calls: Sender<Job>,
    texts: Sender<Job>,
    sent: RefCell<Sent>,
    player: RefCell<Weak<Player>>,
    handler: Cell<Option<u64>>,
    /// Sends the texts soon.
    timer: RefCell<Option<glib::SourceId>>,
    watch: RefCell<Option<glib::SourceId>>,
    /// While fading: the volume before, and the last one set.
    volume: Arc<Mutex<Option<(i64, i64)>>>,
}

impl AirPlay {
    /// OwnTone runs and plays the pipe on this device already.
    pub fn new(name: &str, speaker: u64, owntone: Arc<OwnTone>, round: u64) -> std::io::Result<Rc<Self>> {
        let pipe = open_pipe(&owntone.sound_pipe())?;
        let path = owntone.text_pipe();
        let messages = if path.exists() { Some(Arc::new(Messages::open(&path)?)) } else { None };
        let (calls, texts) = (worker("airplay")?, worker("airplay-text")?);
        Ok(Rc::new_cyclic(|me| Self {
            me: me.clone(),
            name: name.into(),
            speaker,
            owntone,
            round,
            pipe,
            messages,
            calls,
            texts,
            sent: RefCell::default(),
            player: RefCell::default(),
            handler: Cell::new(None),
            timer: RefCell::default(),
            watch: RefCell::default(),
            volume: Arc::default(),
        }))
    }

    fn put(&self, path: &'static str) {
        let o = self.owntone.clone();
        let _ = self.calls.send(Box::new(move || {
            if let Err(e) = o.call("PUT", path, None) {
                log::info!("{e}");
            }
        }));
    }

    /// Several reasons to send the texts close together make one message.
    fn tell_soon(&self, wait: Duration) {
        let me = self.me.clone();
        let id = glib::timeout_add_local_once(wait, move || {
            if let Some(me) = me.upgrade() {
                me.timer.take();
                me.tell();
            }
        });
        if let Some(old) = self.timer.replace(Some(id)) {
            old.remove();
        }
    }

    /// Chapter, author, book and cover for the screen of the TV.
    fn tell(&self) {
        let Some(player) = self.player.borrow().upgrade() else { return };
        let Some(book) = player.book() else { return };
        let title = title(&book, &player);
        let mut sent = self.sent.borrow_mut();
        let shown = cover(&book);
        if sent.file.as_ref() != Some(&shown) {
            sent.file = Some(shown.clone());
            let (o, cover) = (self.owntone.clone(), book.cover_path.clone());
            let _ = self.texts.send(Box::new(move || o.set_cover(cover.as_deref().and_then(jpeg).as_deref())));
        }
        let Some(messages) = self.messages.clone() else { return };
        let with_cover = sent.cover.as_ref() != Some(&shown);
        if with_cover && let Some(wait) = sent.cover_at.and_then(|t| COVERS_APART.checked_sub(t.elapsed())) {
            self.tell_soon(wait);
            return;
        }
        let text = Some((book.id, title.clone()));
        if sent.text == text && !with_cover {
            return;
        }
        sent.text = text;
        let mut data = message("core", "minm", title.as_bytes());
        data.extend(message("core", "asar", book.author.as_bytes()));
        data.extend(message("core", "asal", book.title.as_bytes()));
        if with_cover {
            (sent.cover, sent.cover_at) = (Some(shown), Some(Instant::now()));
            // OwnTone tells the TV about a cover only with the next text after it
            let me = self.me.clone();
            glib::timeout_add_local_once(COVERS_APART, move || {
                if let Some(me) = me.upgrade().filter(|me| me.handler.get().is_some()) {
                    me.sent.borrow_mut().text = None;
                    me.tell();
                }
            });
        }
        let cover = book.cover_path.clone().filter(|_| with_cover);
        let _ = self.texts.send(Box::new(move || {
            if let Some(picture) = cover.as_deref().and_then(jpeg) {
                data.extend(message("ssnc", "PICT", &picture));
            }
            if !messages.write(&data, Duration::from_secs(5)) {
                log::info!("OwnTone doesn't read title and cover");
            }
        }));
    }
}

fn title(book: &Book, player: &Player) -> String {
    let chapter = player.chapter().filter(|_| book.chapters.len() > 1);
    chapter.map_or_else(|| book.title.clone(), |c| c.title)
}

impl Output for AirPlay {
    fn name(&self) -> &str {
        &self.name
    }

    fn sink(&self) -> Result<gst::Element, glib::Error> {
        // sync=false: not by the clock here. OwnTone reads as fast as the TV plays, and the full pipe holds the player.
        let all = format!(
            "audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate={RATE},channels=2,layout=interleaved ! \
             fdsink name=out sync=false"
        );
        let bin = gst::parse::bin_from_description(&all, true)?;
        if let Some(out) = bin.by_name("out") {
            out.set_property("fd", self.pipe.as_raw_fd());
        }
        Ok(bin.upcast())
    }

    fn latency(&self) -> f64 {
        queued(&self.pipe) as f64 / f64::from(RATE * 4) + BUFFERED
    }

    fn attach(self: Rc<Self>, player: &Rc<Player>) {
        self.player.replace(Rc::downgrade(player));
        let me = Rc::downgrade(&self);
        self.handler.set(Some(player.events().connect(move |e| {
            if matches!(e, Event::Book | Event::Chapter)
                && let Some(me) = me.upgrade()
            {
                me.tell_soon(Duration::from_millis(500));
            }
        })));
        self.tell_soon(Duration::from_millis(500));
        let me = Rc::downgrade(&self);
        self.watch.replace(Some(glib::timeout_add_seconds_local(2, move || {
            let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
            // another round: it was stopped on purpose, to connect to the next device
            if me.owntone.round() != me.round || me.owntone.running() {
                return glib::ControlFlow::Continue;
            }
            me.watch.take();
            log::warn!("OwnTone stopped while playing");
            if let Some(p) = me.player.borrow().upgrade() {
                // nothing reads the pipe any more, and playing would just hang
                p.output_lost(&format!("Lost the connection to {}", me.name));
            }
            glib::ControlFlow::Break
        })));
    }

    fn alive(&self) -> bool {
        self.owntone.round() == self.round && self.owntone.running()
    }

    fn on_play(&self) {
        self.put("/player/play");
        // OwnTone forgets the cover when it pauses
        let mut sent = self.sent.borrow_mut();
        (sent.cover, sent.text) = (None, None);
        self.tell_soon(Duration::from_millis(300));
    }

    fn on_pause(&self) {
        self.put("/player/pause");
    }

    fn on_seek(&self) {
        drain(&self.pipe); // the sound from before the jump
        if let Some(m) = self.messages.clone() {
            let flush = message("ssnc", "pfls", b"");
            let _ = self.texts.send(Box::new(move || {
                m.write(&flush, Duration::from_millis(500));
            }));
        }
        self.sent.borrow_mut().text = None; // flushing clears it on the TV too
        self.tell_soon(Duration::from_millis(300));
    }

    fn set_fade(&self, level: f64) {
        let (o, speaker, volume) = (self.owntone.clone(), self.speaker, self.volume.clone());
        let _ = self.calls.send(Box::new(move || {
            let mut volume = volume.lock().unwrap_or_else(|e| e.into_inner());
            if volume.is_none() && level >= 1.0 {
                return;
            }
            let (before, last) = volume.unwrap_or_else(|| {
                let now = o.volume(speaker).ok().flatten().unwrap_or(60);
                (now, now)
            });
            let new = (before as f64 * level.clamp(0.0, 1.0)).round() as i64;
            if new != last
                && let Err(e) = o.set_volume(speaker, new)
            {
                log::info!("{e}");
            }
            *volume = (level < 1.0).then_some((before, new));
        }));
    }

    fn stop(&self) {
        if let (Some(id), Some(p)) = (self.handler.take(), self.player.borrow().upgrade()) {
            p.events().disconnect(id);
        }
        for timer in [&self.timer, &self.watch] {
            if let Some(id) = timer.take() {
                id.remove();
            }
        }
        self.set_fade(1.0); // the device gets its volume back
        let (o, round) = (self.owntone.clone(), self.round);
        let _ = self.calls.send(Box::new(move || o.stop_round(round)));
    }
}
