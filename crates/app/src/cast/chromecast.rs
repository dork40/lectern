//! Chromecast, Google TV and speakers with Google Cast, through the `rust_cast` crate.
//!
//! The crate can't set a speed, so a changed speed comes as a stream from Lectern (see `Session::load`). It also waits
//! for answers without a limit. That blocks only this device's thread, and the player notices the silence.
use super::session::{Answer, Loaded, Remote, Result, State};
use rust_cast::channels::heartbeat::HeartbeatResponse;
use rust_cast::channels::media::{
    IdleReason, Image, LoadOptions, Media, Metadata, MusicTrackMediaMetadata, PlayerState, ResumeState, StatusEntry,
    StreamType,
};
use rust_cast::channels::receiver::{Application, CastDeviceApp};
use rust_cast::{CastDevice, ChannelMessage};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const RECEIVER: &str = "receiver-0";

pub struct Chromecast {
    host: String,
    port: u16,
    device: CastDevice<'static>,
    app: Option<Application>,
    /// Number of what is playing there.
    media: Option<i32>,
    playing: bool,
    /// The volume before fading, and the last one set.
    before: Option<f64>,
    sent: f64,
}

impl Chromecast {
    pub fn new(host: &str, port: u16) -> Result<Self> {
        let device = Self::connect(host, port)?;
        let host = host.to_string();
        let me = Self { host, port, device, app: None, media: None, playing: false, before: None, sent: 1.0 };
        me.stay_connected()?;
        Ok(me)
    }

    fn connect(host: &str, port: u16) -> Result<CastDevice<'static>> {
        // the crate would wait for minutes for a device that isn't there
        let address = (host, port).to_socket_addrs()?.next().ok_or("no address")?;
        TcpStream::connect_timeout(&address, Duration::from_secs(6))?;
        // these devices have certificates of their own making; all apps accept them
        let device = CastDevice::connect_without_host_verification(host.to_string(), port)?;
        device.connection.connect(RECEIVER)?;
        Ok(device)
    }

    /// Ask for a sign of life and read everything up to the answer, answering the device's own questions.
    fn stay_connected(&self) -> Result<()> {
        self.device.heartbeat.ping()?;
        loop {
            match self.device.receive() {
                Ok(ChannelMessage::Heartbeat(HeartbeatResponse::Ping)) => self.device.heartbeat.pong()?,
                Ok(ChannelMessage::Heartbeat(HeartbeatResponse::Pong)) => return Ok(()),
                Err(e @ rust_cast::errors::Error::Io(_)) => return Err(e.into()),
                _ => {} // news nobody asked for, or something the crate can't read
            }
        }
    }

    /// Our player, if it is still on the screen.
    fn still_there(&mut self) -> Result<Option<Application>> {
        let Some(app) = self.app.clone() else { return Ok(None) };
        let all = self.device.receiver.get_status()?.applications;
        if !all.iter().any(|a| a.session_id == app.session_id) {
            (self.app, self.media) = (None, None);
        }
        Ok(self.app.clone())
    }

    fn with_media(
        &mut self,
        f: impl FnOnce(&CastDevice, String, i32) -> std::result::Result<StatusEntry, rust_cast::errors::Error>,
    ) -> Result<()> {
        let app = self.still_there()?.ok_or("the player was closed on the device")?;
        let media = self.media.ok_or("nothing is loaded")?;
        f(&self.device, app.transport_id, media)?;
        Ok(())
    }
}

impl Remote for Chromecast {
    fn load(&mut self, w: &Loaded, _: &AtomicBool) -> Result<()> {
        let app = match self.still_there()? {
            Some(app) => app,
            None => {
                let app = self.device.receiver.launch_app(&CastDeviceApp::DefaultMediaReceiver)?;
                self.device.connection.connect(app.transport_id.clone())?;
                self.app.insert(app).clone()
            }
        };
        let text = |t: &str| Some(t.to_string()).filter(|t| !t.is_empty());
        let about = MusicTrackMediaMetadata {
            title: text(&w.title),
            artist: text(&w.author),
            album_name: text(&w.album),
            images: w.cover.iter().map(|c| Image::new(c.clone())).collect(),
            ..MusicTrackMediaMetadata::default()
        };
        let media = Media {
            content_id: w.url.clone(),
            stream_type: StreamType::Buffered,
            content_type: w.content_type.into(),
            metadata: Some(Metadata::MusicTrack(about)),
            duration: None,
        };
        let how = LoadOptions { current_time: w.start, autoplay: w.autoplay };
        self.playing = w.autoplay;
        let status = self.device.media.load_with_opts(app.transport_id, app.session_id, &media, how)?;
        self.media = status.entries.first().map(|e| e.media_session_id);
        Ok(())
    }

    fn play(&mut self) -> Result<()> {
        self.playing = true;
        self.with_media(|d, to, m| d.media.play(to, m))
    }

    fn pause(&mut self) -> Result<()> {
        self.playing = false;
        self.with_media(|d, to, m| d.media.pause(to, m))
    }

    fn seek(&mut self, to: f64) -> Result<()> {
        let then = if self.playing { ResumeState::PlaybackStart } else { ResumeState::PlaybackPause };
        self.with_media(|d, app, m| d.media.seek(app, m, Some(to as f32), Some(then)))
    }

    fn mend(&mut self) -> Result<()> {
        if self.stay_connected().is_ok() {
            return Err("the connection is fine".into());
        }
        self.device = Self::connect(&self.host, self.port)?;
        if let Some(app) = self.still_there()? {
            self.device.connection.connect(app.transport_id)?;
        }
        log::info!("connected to the Chromecast again");
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(app) = self.still_there()? {
            self.device.receiver.stop_app(app.session_id)?;
        }
        Ok(())
    }

    fn ask(&mut self) -> Result<Answer> {
        self.stay_connected()?;
        let Some(app) = self.still_there()? else { return Ok(Answer::new(State::Idle, None)) };
        let status = self.device.media.get_status(app.transport_id, None)?;
        let Some(e) = status.entries.first() else { return Ok(Answer::new(State::Idle, None)) };
        self.media = Some(e.media_session_id);
        let position = e.current_time.map(f64::from);
        let state = match e.player_state {
            PlayerState::Playing => State::Playing,
            PlayerState::Paused => State::Paused,
            PlayerState::Buffering => State::Buffering,
            PlayerState::Idle if e.idle_reason == Some(IdleReason::Error) => {
                return Err(super::session::Fatal("The cast device couldn't play this file".into()).into());
            }
            PlayerState::Idle => State::Idle,
        };
        Ok(Answer { state, position, finished: e.idle_reason == Some(IdleReason::Finished) })
    }

    fn fade(&mut self, level: f64) -> Result<()> {
        if self.before.is_none() {
            if level >= 1.0 {
                return Ok(());
            }
            self.before = Some(self.device.receiver.get_status()?.volume.level.map_or(1.0, f64::from));
            self.sent = self.before.unwrap_or(1.0);
        }
        let new = (self.before.unwrap_or(1.0) * level * 100.0).round() / 100.0;
        if (new - self.sent).abs() >= 0.03 || level >= 1.0 {
            self.device.receiver.set_volume(new as f32)?;
            self.sent = new;
        }
        if level >= 1.0 {
            self.before = None;
        }
        Ok(())
    }
}
