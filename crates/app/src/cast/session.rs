//! One device that plays the book by itself. All talking to it happens on one thread of its own; the window only leaves
//! orders and reads the clock.
use lectern_core::cast::server::{MediaServer, Stream};
use lectern_core::cast::{content_type, local_ip_for};
use lectern_core::effects::EffectSettings;
use lectern_core::models::{Book, Track};
use std::cell::{Cell, RefCell};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Playing,
    Paused,
    Buffering,
    Idle,
}

/// What a device says when asked.
#[derive(Debug, Clone, Copy)]
pub struct Answer {
    pub state: State,
    /// Seconds into what it was given.
    pub position: Option<f64>,
    /// Idle because everything was played, if it says so.
    pub finished: bool,
}

impl Answer {
    pub fn new(state: State, position: Option<f64>) -> Self {
        Self { state, position, finished: false }
    }
}

/// What the player is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Now(State),
    Finished,
    Failed(String),
}

/// What a device gets to play.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub url: String,
    pub content_type: &'static str,
    /// Where the device has to begin, in seconds.
    pub start: f64,
    /// How long that plays there.
    pub length: f64,
    pub title: String,
    pub author: String,
    pub album: String,
    pub cover: Option<String>,
    pub autoplay: bool,
}

type Error = Box<dyn std::error::Error>;
pub type Result<T> = std::result::Result<T, Error>;

/// The language of one kind of device. Used by the session's thread only.
pub trait Remote {
    /// `closing` is set when Lectern goes back to its own sound: stop waiting then.
    fn load(&mut self, what: &Loaded, closing: &AtomicBool) -> Result<()>;
    fn play(&mut self) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn ask(&mut self) -> Result<Answer>;
    /// Only for devices that play the files themselves.
    fn seek(&mut self, _: f64) -> Result<()> {
        Err("this device can't seek".into())
    }
    /// The connection may be broken: make a new one. An error if that's impossible or useless.
    fn mend(&mut self) -> Result<()> {
        Err("it has no lasting connection".into())
    }
    /// 1.0 is the volume it had.
    fn fade(&mut self, _: f64) -> Result<()> {
        Ok(())
    }
}

/// An error that ends playing there, with a text for the listener.
#[derive(Debug)]
pub struct Fatal(pub String);

impl std::fmt::Display for Fatal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Fatal {}

enum Order {
    Load(Loaded, u64),
    Seek(f64, u64),
    Play(u64),
    Pause(u64),
    Fade(f64),
}

/// How long a device may go on saying what it did before an order.
const SETTLE: Duration = Duration::from_secs(3);

/// Where the device is: base + (seconds it reported + time since then) × rate.
struct Clock {
    base: f64,
    rate: f64,
    reported: f64,
    at: Instant,
    state: State,
    length: f64,
    loaded: Instant,
    /// It has played since the last load.
    played: bool,
    /// The device has nothing loaded any more: everything was played, or somebody closed it there.
    gone: bool,
    answered: Instant,
    /// The last order: to play or to pause.
    wanted: State,
    ordered: Instant,
}

impl Clock {
    fn device(&self) -> f64 {
        self.reported + if self.state == State::Playing { self.at.elapsed().as_secs_f64() } else { 0.0 }
    }

    fn position(&self) -> f64 {
        self.base + self.device() * self.rate
    }

    /// Take over an answer; returns what it means for the player.
    fn update(&mut self, a: Answer) -> Status {
        let known = self.device();
        self.answered = Instant::now();
        let mut state = a.state;
        let other = matches!(state, State::Playing | State::Paused) && state != self.wanted;
        if other && self.ordered.elapsed() < SETTLE {
            return Status::Now(self.wanted); // it hasn't got there yet
        }
        let position = match (a.position, state) {
            (None, _) => known,
            (Some(p), State::Idle) => p.max(known), // many start again at 0 when they stop
            (Some(p), _) => p,
        };
        (self.reported, self.at) = (position, Instant::now());
        self.gone &= state == State::Idle;
        let mut status = None;
        match state {
            State::Playing => self.played = true,
            State::Idle if self.played || a.finished && !self.gone => {
                self.state = State::Paused;
                if a.finished || self.position() >= self.length - 3.0 {
                    status = Some(Status::Finished);
                    (self.played, self.gone) = (false, true); // it has to be loaded again
                } else {
                    (self.gone, state) = (true, State::Paused);
                }
            }
            State::Idle if self.loaded.elapsed() < Duration::from_secs(20) => state = State::Buffering,
            _ => {}
        }
        self.state = state;
        status.unwrap_or(Status::Now(state))
    }
}

struct Shared {
    clock: Mutex<Clock>,
    closing: AtomicBool,
    /// Counts loads and seeks. What was asked before the latest one doesn't count.
    round: AtomicU64,
}

impl Shared {
    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The book as it was loaded last.
#[derive(Clone)]
struct Current {
    book: Book,
    track: Track,
    effects: EffectSettings,
}

pub struct Session {
    pub name: String,
    pub ip: IpAddr,
    /// The device gets the files as they are and seeks in them; otherwise a stream with everything in it.
    files: bool,
    server: Arc<MediaServer>,
    shared: Arc<Shared>,
    orders: RefCell<Option<Sender<Order>>>,
    pub statuses: async_channel::Receiver<Status>,
    current: RefCell<Option<Current>>,
    playing: Cell<bool>,
    /// Breaks when the thread is done.
    ended: Receiver<()>,
}

impl Session {
    /// Connect to a device. `make` runs on the session's thread; call this from another one than the window's.
    pub fn connect<R: Remote>(
        name: &str,
        host: &str,
        server: Arc<MediaServer>,
        files: bool,
        make: impl FnOnce() -> Result<R> + Send + 'static,
    ) -> std::result::Result<Self, String> {
        let ip = local_ip_for(host.split(':').next().unwrap_or(host)).map_err(|e| e.to_string())?;
        let now = Instant::now();
        let clock = Clock {
            base: 0.0,
            rate: 1.0,
            reported: 0.0,
            at: now,
            state: State::Idle,
            length: 0.0,
            loaded: now,
            played: false,
            gone: false,
            answered: now,
            wanted: State::Paused,
            ordered: now,
        };
        let shared =
            Arc::new(Shared { clock: Mutex::new(clock), closing: AtomicBool::new(false), round: AtomicU64::new(0) });
        let (orders, todo) = channel();
        let (tell, statuses) = async_channel::unbounded();
        let (ready, connected) = channel();
        let (end, ended) = channel();
        let (s, n) = (shared.clone(), name.to_string());
        std::thread::Builder::new()
            .name("cast".into())
            .spawn(move || match make() {
                Ok(device) => {
                    let _ = ready.send(Ok(()));
                    run(device, &s, &todo, &tell, &n);
                    drop(end);
                }
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                }
            })
            .map_err(|e| e.to_string())?;
        connected.recv_timeout(Duration::from_secs(25)).map_err(|_| "it doesn't answer")??;
        Ok(Self {
            name: name.into(),
            ip,
            files,
            server,
            shared,
            orders: RefCell::new(Some(orders)),
            statuses,
            current: RefCell::default(),
            playing: Cell::new(false),
            ended,
        })
    }

    pub fn supports_effects(&self) -> bool {
        !self.files
    }

    fn order(&self, o: Order) {
        if let Some(orders) = self.orders.borrow().as_ref() {
            let _ = orders.send(o);
        }
    }

    pub fn load(&self, book: &Book, track: &Track, local: f64, autoplay: bool, rate: f64, effects: &EffectSettings) {
        self.playing.set(autoplay);
        self.current.replace(Some(Current { book: book.clone(), track: track.clone(), effects: effects.clone() }));
        // devices that play files know no other speed than 1 here, so a changed speed comes as a stream
        let as_file = self.files && (rate - 1.0).abs() < 0.01;
        let cover = book.cover_path.as_deref().filter(|p| std::path::Path::new(p).is_file());
        self.server.clear();
        let url = if as_file {
            self.server.file_url(&track.path, self.ip)
        } else {
            let effects = (!self.files).then(|| effects.clone());
            self.server.stream_url(Stream { path: track.path.clone(), start: local, rate, effects }, self.ip)
        };
        let url = match url {
            Ok(u) => u,
            Err(e) => {
                log::error!("cannot offer a file: {e}");
                return;
            }
        };
        let round = self.shared.round.fetch_add(1, Relaxed) + 1;
        {
            let mut c = self.shared.clock();
            (c.base, c.rate, c.reported) = if as_file { (0.0, 1.0, local) } else { (local, rate, 0.0) };
            (c.state, c.length, c.played, c.gone) = (State::Buffering, track.duration, false, false);
            (c.loaded, c.at, c.answered) = (Instant::now(), Instant::now(), Instant::now());
            (c.wanted, c.ordered) = (if autoplay { State::Playing } else { State::Paused }, Instant::now());
        }
        let what = Loaded {
            url,
            content_type: if as_file { content_type(&track.path) } else { "audio/mpeg" },
            start: if as_file { local } else { 0.0 },
            length: if as_file { track.duration } else { (track.duration - local) / rate },
            title: if track.title.is_empty() { book.title.clone() } else { track.title.clone() },
            author: book.author.clone(),
            album: book.title.clone(),
            cover: cover.and_then(|p| self.server.file_url(p, self.ip).ok()),
            autoplay,
        };
        log::info!("playing on {} from {local:.1} s at {rate}×", self.name);
        self.order(Order::Load(what, round));
    }

    fn again(&self, local: f64, rate: f64) {
        let current = self.current.borrow().clone();
        if let Some(c) = current {
            self.load(&c.book, &c.track, local, self.playing.get(), rate, &c.effects);
        }
    }

    fn rate(&self) -> f64 {
        self.shared.clock().rate
    }

    pub fn play(&self) {
        self.playing.set(true);
        let gone = self.shared.clock().gone;
        if gone {
            self.again(self.position(), self.rate()); // closed on the device: start there again
        } else {
            let round = self.want(State::Playing);
            self.order(Order::Play(round));
        }
    }

    pub fn pause(&self) {
        self.playing.set(false);
        let round = self.want(State::Paused);
        self.order(Order::Pause(round));
    }

    /// Somebody started or paused it on the device.
    pub fn follow(&self, playing: bool) {
        self.playing.set(playing);
    }

    fn want(&self, state: State) -> u64 {
        let mut c = self.shared.clock();
        (c.wanted, c.ordered) = (state, Instant::now());
        if state == State::Paused && c.state == State::Playing {
            // the place stands still from now on, not only once the device has answered
            (c.reported, c.at, c.state) = (c.device(), Instant::now(), State::Paused);
        }
        self.shared.round.fetch_add(1, Relaxed) + 1
    }

    pub fn seek(&self, local: f64) {
        let (by_itself, gone) = {
            let c = self.shared.clock();
            (self.files && c.base == 0.0 && c.rate == 1.0, c.gone)
        };
        if !by_itself || gone {
            self.again(local, self.rate());
            return;
        }
        let round = self.shared.round.fetch_add(1, Relaxed) + 1;
        {
            let mut c = self.shared.clock();
            (c.reported, c.at, c.state) = (local, Instant::now(), State::Buffering);
        }
        self.order(Order::Seek(local, round));
    }

    pub fn set_rate(&self, rate: f64) {
        self.again(self.position(), rate);
    }

    pub fn set_effects(&self, effects: &EffectSettings) {
        if let Some(c) = self.current.borrow_mut().as_mut() {
            c.effects = effects.clone();
        }
        if !self.files {
            self.again(self.position(), self.rate());
        }
    }

    pub fn set_fade(&self, level: f64) {
        self.order(Order::Fade(level.clamp(0.0, 1.0)));
    }

    /// Seconds into the file.
    pub fn position(&self) -> f64 {
        self.shared.clock().position()
    }

    /// How long the device hasn't answered.
    pub fn silent_for(&self) -> Duration {
        self.shared.clock().answered.elapsed()
    }

    /// Stop playing there. The addresses it was given stop working.
    pub fn stop(&self) {
        // later calls must not take away what the next session offers
        if let Some(orders) = self.orders.take() {
            self.shared.closing.store(true, Relaxed);
            drop(orders); // ends the thread
            self.server.clear();
        }
    }

    /// Before the program ends: give the device time to hear that it should stop.
    pub fn wait_for_end(&self, limit: Duration) {
        let _ = self.ended.recv_timeout(limit);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    mut device: impl Remote,
    shared: &Shared,
    todo: &Receiver<Order>,
    tell: &async_channel::Sender<Status>,
    name: &str,
) {
    let (mut round, mut loaded) = (0, false);
    loop {
        let mut orders = match todo.recv_timeout(Duration::from_secs(1)) {
            Ok(o) => vec![o],
            Err(RecvTimeoutError::Timeout) => vec![],
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if matches!(orders.first(), Some(Order::Load(..))) {
            // a new book comes with its speed, its effects and the order to play right behind it
            std::thread::sleep(Duration::from_millis(60));
        }
        orders.extend(todo.try_iter());
        let orders = needed(orders);
        for order in orders {
            if shared.closing.load(Relaxed) {
                break;
            }
            match &order {
                Order::Load(_, r) => (round, loaded) = (*r, true),
                Order::Seek(_, r) | Order::Play(r) | Order::Pause(r) => round = *r,
                Order::Fade(_) => {}
            }
            let give = |device: &mut dyn Remote| match &order {
                Order::Load(what, _) => device.load(what, &shared.closing),
                Order::Seek(to, _) => device.seek(*to),
                Order::Play(_) => device.play(),
                Order::Pause(_) => device.pause(),
                Order::Fade(level) => device.fade(*level),
            };
            let mut done = give(&mut device);
            if done.as_ref().is_err_and(|e| !e.is::<Fatal>()) && device.mend().is_ok() {
                done = give(&mut device);
            }
            if let Err(e) = done {
                log::warn!("{name}: {e}");
                if let Some(Fatal(text)) = e.downcast_ref() {
                    let _ = tell.send_blocking(Status::Failed(text.clone()));
                    loaded = false;
                }
            }
        }
        if shared.closing.load(Relaxed) || !loaded {
            continue;
        }
        match device.ask() {
            Ok(answer) => {
                let mut clock = shared.clock();
                if shared.round.load(Relaxed) == round {
                    let status = clock.update(answer);
                    drop(clock);
                    if tell.send_blocking(status).is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                log::debug!("{name} doesn't answer: {e}");
                let _ = device.mend();
                if let Some(Fatal(text)) = e.downcast_ref() {
                    let _ = tell.send_blocking(Status::Failed(text.clone()));
                    loaded = false;
                }
            }
        }
    }
    let _ = device.fade(1.0);
    if let Err(e) = device.stop() {
        log::info!("{name}: {e}");
    }
}

/// Many orders come together while the slider moves. Only the last load matters, and what follows it.
fn needed(mut orders: Vec<Order>) -> Vec<Order> {
    let Some(last) = orders.iter().rposition(|o| matches!(o, Order::Load(..))) else { return orders };
    let fade = orders.drain(..last).rfind(|o| matches!(o, Order::Fade(_)));
    let mut out: Vec<Order> = Vec::new();
    for o in orders {
        match (out.first_mut(), o) {
            // starting right away saves an order that some devices don't take while they load
            (Some(Order::Load(what, round)), Order::Play(r)) => (what.autoplay, *round) = (true, r),
            (Some(Order::Load(what, round)), Order::Pause(r)) => (what.autoplay, *round) = (false, r),
            (_, o) => out.push(o),
        }
    }
    out.extend(fade);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(played: bool) -> Clock {
        let now = Instant::now();
        let (base, rate, length) = (10.0, 2.0, 100.0);
        let (state, wanted, gone) = (State::Playing, State::Playing, false);
        let ordered = now.checked_sub(SETTLE).unwrap();
        let (at, loaded, answered) = (now, now, now);
        Clock { base, rate, reported: 5.0, at, state, length, loaded, played, gone, answered, wanted, ordered }
    }

    #[test]
    fn place_and_end() {
        let mut c = clock(false);
        assert_eq!(c.update(Answer::new(State::Idle, None)), Status::Now(State::Buffering), "still starting");
        assert_eq!(c.update(Answer::new(State::Playing, Some(7.0))), Status::Now(State::Playing));
        assert!((c.position() - 24.0).abs() < 0.1);
        assert_eq!(c.update(Answer::new(State::Idle, Some(0.0))), Status::Now(State::Paused), "closed on the device");
        assert!(c.gone && (c.position() - 24.0).abs() < 0.1);
        c.update(Answer::new(State::Playing, Some(44.0)));
        assert_eq!(c.update(Answer::new(State::Idle, Some(0.0))), Status::Finished);
        let mut c = clock(true);
        assert_eq!(c.update(Answer { finished: true, ..Answer::new(State::Idle, None) }), Status::Finished);
        assert_eq!(c.update(Answer::new(State::Idle, None)), Status::Now(State::Buffering), "said only once");
        // an answer from before the order doesn't switch the player back
        let mut c = clock(true);
        (c.wanted, c.ordered) = (State::Paused, Instant::now());
        assert_eq!(c.update(Answer::new(State::Playing, Some(6.0))), Status::Now(State::Paused));
        c.ordered = Instant::now().checked_sub(SETTLE).unwrap();
        assert_eq!(c.update(Answer::new(State::Playing, Some(6.0))), Status::Now(State::Playing), "started there");
    }

    #[test]
    fn orders_that_come_together() {
        let load = |url: &str| {
            let (title, author, album) = Default::default();
            let (url, content_type, cover, autoplay) = (url.to_string(), "", None, false);
            Loaded { url, content_type, start: 0.0, length: 9.0, title, author, album, cover, autoplay }
        };
        let left = needed(vec![
            Order::Load(load("a"), 1),
            Order::Fade(0.5),
            Order::Seek(3.0, 2),
            Order::Load(load("b"), 3),
            Order::Play(4),
        ]);
        assert!(matches!(&left[0], Order::Load(w, 4) if w.url == "b" && w.autoplay));
        assert!(matches!(left[1], Order::Fade(_)) && left.len() == 2);
        assert_eq!(needed(vec![Order::Play(1), Order::Pause(2)]).len(), 2);
    }
}
