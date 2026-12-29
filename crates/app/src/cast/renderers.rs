//! Roku and DLNA as devices of a session.
use super::session::{Answer, Fatal, Loaded, Remote, Result, State};
use lectern_core::cast::Error;
use lectern_core::cast::dlna::{self, RENDERING, TRANSPORT};
use lectern_core::cast::roku::{self, Playing};
use lectern_core::cast::server::MediaServer;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A Roku. In its limited mode (the default) it can be started and paused, but not asked where it is. Lectern then runs
/// a clock of its own, from the moment the TV fetches the stream.
pub struct Roku {
    pub host: String,
    pub server: Arc<MediaServer>,
    pub limited: bool,
    /// The channel that plays.
    app: u32,
    clock: (State, f64, Instant),
    /// Seconds the stream lasts.
    length: f64,
}

/// Between fetching the stream and hearing it.
const LATENCY: Duration = Duration::from_millis(1200);

impl Roku {
    pub fn new(host: String, server: Arc<MediaServer>) -> Result<Self> {
        let limited = match roku::get(&host, "/query/media-player") {
            Ok(_) => false,
            Err(Error::Status(403)) => true,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            host,
            server,
            limited,
            app: roku::MEDIA_ASSISTANT,
            clock: (State::Idle, 0.0, Instant::now()),
            length: 0.0,
        })
    }

    fn seconds(&self) -> f64 {
        let (state, at, since) = self.clock;
        if state == State::Playing { at + Instant::now().saturating_duration_since(since).as_secs_f64() } else { at }
    }

    fn switch_to(&mut self, want: State) -> Result<()> {
        let now = if self.limited { self.clock.0 } else { self.ask()?.state };
        // the key is a switch
        if now != want && matches!(now, State::Playing | State::Paused) {
            let at = self.seconds();
            roku::press(&self.host, "Play")?;
            self.clock = (want, at, Instant::now());
        }
        Ok(())
    }
}

fn sleep_until(end: Instant, closing: &AtomicBool, mut done: impl FnMut() -> bool) -> bool {
    while Instant::now() < end && !closing.load(Relaxed) {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

impl Remote for Roku {
    fn load(&mut self, w: &Loaded, closing: &AtomicBool) -> Result<()> {
        (self.clock, self.length) = ((State::Buffering, 0.0, Instant::now()), w.length);
        let app = roku::launch(&self.host, &w.url, &w.title, &w.author, &w.album, w.cover.as_deref())?;
        self.app = app.ok_or_else(|| Fatal(roku::NO_RECEIVER.into()))?;
        let end = Instant::now() + Duration::from_secs(15);
        if self.limited {
            let mut begun = None;
            let server = self.server.clone();
            sleep_until(end, closing, || {
                begun = server.begun(&w.url);
                begun.is_some()
            });
            let begun = begun.ok_or("the TV never fetched the stream")?;
            self.clock = (State::Playing, 0.0, begun + LATENCY);
            if !w.autoplay {
                sleep_until(begun + LATENCY, closing, || false);
            }
        } else if !w.autoplay {
            sleep_until(end, closing, || self.ask().is_ok_and(|a| a.state == State::Playing));
        }
        if w.autoplay { Ok(()) } else { self.pause() } // it always starts by itself
    }

    fn play(&mut self) -> Result<()> {
        self.switch_to(State::Playing)
    }

    fn pause(&mut self) -> Result<()> {
        self.switch_to(State::Paused)
    }

    fn stop(&mut self) -> Result<()> {
        let there =
            if self.limited { roku::app_on_screen(&self.host, self.app)? } else { self.ask()?.state != State::Idle };
        if there { Ok(roku::press(&self.host, "Back")?) } else { Ok(()) }
    }

    fn ask(&mut self) -> Result<Answer> {
        if self.limited {
            if self.clock.0 == State::Buffering {
                return Ok(Answer::new(State::Buffering, None));
            }
            let there = roku::app_on_screen(&self.host, self.app)?;
            if there && Instant::now() < self.clock.2 {
                return Ok(Answer::new(State::Buffering, None)); // fetched, but not heard yet
            }
            let there = there && self.seconds() < self.length;
            return Ok(Answer::new(if there { self.clock.0 } else { State::Idle }, Some(self.seconds())));
        }
        let (state, position) = roku::parse_player(&roku::get(&self.host, "/query/media-player")?);
        let state = match state {
            Playing::Play => State::Playing,
            Playing::Pause => State::Paused,
            Playing::Buffer => State::Buffering,
            Playing::Nothing => State::Idle,
        };
        Ok(Answer::new(state, position))
    }
}

pub struct Dlna {
    pub control: String,
    pub volume: Option<String>,
    /// The volume before fading.
    before: Option<f64>,
}

impl Dlna {
    pub fn new(control: String, volume: Option<String>) -> Result<Self> {
        let me = Self { control, volume, before: None };
        me.tell("GetTransportInfo", &[])?; // is it there at all?
        Ok(me)
    }

    fn tell(
        &self,
        action: &str,
        more: &[(&str, &str)],
    ) -> lectern_core::cast::Result<std::collections::HashMap<String, String>> {
        dlna::soap(&self.control, TRANSPORT, action, &[&[("InstanceID", "0")], more].concat(), 5)
    }

    fn sound(
        &self,
        url: &str,
        action: &str,
        more: &[(&str, &str)],
    ) -> Result<std::collections::HashMap<String, String>> {
        let args = [&[("InstanceID", "0"), ("Channel", "Master")], more].concat();
        Ok(dlna::soap(url, RENDERING, action, &args, 5)?)
    }
}

impl Remote for Dlna {
    fn load(&mut self, w: &Loaded, _: &AtomicBool) -> Result<()> {
        let _ = self.tell("Stop", &[]); // some refuse this while stopped
        let about = dlna::describe(&w.url, &w.title, &w.author, &w.album, w.cover.as_deref());
        self.tell("SetAVTransportURI", &[("CurrentURI", &w.url), ("CurrentURIMetaData", &about)])?;
        if w.autoplay { self.play() } else { Ok(()) }
    }

    fn play(&mut self) -> Result<()> {
        self.tell("Play", &[("Speed", "1")])?;
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        self.tell("Pause", &[])?;
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.tell("Stop", &[])?;
        Ok(())
    }

    fn ask(&mut self) -> Result<Answer> {
        let info = self.tell("GetTransportInfo", &[])?;
        let place = self.tell("GetPositionInfo", &[])?;
        let state = match info.get("CurrentTransportState").map_or("", String::as_str) {
            "PLAYING" => State::Playing,
            "PAUSED_PLAYBACK" => State::Paused,
            "TRANSITIONING" => State::Buffering,
            _ => State::Idle,
        };
        Ok(Answer::new(state, place.get("RelTime").and_then(|t| dlna::parse_time(t))))
    }

    fn fade(&mut self, level: f64) -> Result<()> {
        let Some(url) = self.volume.clone() else { return Ok(()) };
        if self.before.is_none() {
            if level >= 1.0 {
                return Ok(());
            }
            let now = self.sound(&url, "GetVolume", &[])?;
            self.before = Some(now.get("CurrentVolume").and_then(|v| v.parse().ok()).unwrap_or(30.0));
        }
        let new = (self.before.unwrap_or(30.0) * level).round() as i64;
        self.sound(&url, "SetVolume", &[("DesiredVolume", &new.to_string())])?;
        if level >= 1.0 {
            self.before = None;
        }
        Ok(())
    }
}
