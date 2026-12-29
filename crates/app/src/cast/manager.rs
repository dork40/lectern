//! Finds devices and connects to them. Everything slow happens on other threads.
use super::chromecast::Chromecast;
use super::renderers::{Dlna, Roku};
use super::{Output, Session, encode};
use crate::events::{Event, Events};
use gtk::{gio, glib};
use lectern_core::cast::server::MediaServer;
use lectern_core::cast::{Device, Kind, PORT, find};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[cfg(unix)]
use lectern_core::cast::{airplay as pairing, owntone, owntone::OwnTone};

pub enum Connected {
    /// The device plays by itself.
    Session(Rc<Session>),
    /// The sound from here goes there.
    Output(Rc<dyn Output>),
}

#[derive(Default)]
struct State {
    devices: RefCell<Vec<Device>>,
    scanning: Cell<bool>,
    connecting: RefCell<Option<String>>,
    /// Waits for the code the TV shows. Without one, pairing is given up.
    code: RefCell<Option<Sender<Option<String>>>>,
    server: OnceCell<Arc<MediaServer>>,
}

pub struct Casting {
    state: Rc<State>,
    events: Rc<Events>,
    #[cfg(unix)]
    owntone: Arc<OwnTone>,
}

/// What the connecting thread brings back.
enum Made {
    Session(Box<Session>),
    #[cfg(unix)]
    AirPlay {
        speaker: u64,
        round: u64,
    },
}

impl Casting {
    /// `data`: Lectern's own data folder.
    pub fn new(events: Rc<Events>, data: &Path) -> Self {
        #[cfg(not(unix))]
        let _ = data;
        Self {
            state: Rc::default(),
            events,
            #[cfg(unix)]
            owntone: Arc::new(OwnTone::new(data)),
        }
    }

    pub fn devices(&self) -> Vec<Device> {
        self.state.devices.borrow().clone()
    }

    pub fn scanning(&self) -> bool {
        self.state.scanning.get()
    }

    /// Name of the device it is connecting to.
    pub fn connecting(&self) -> Option<String> {
        self.state.connecting.borrow().clone()
    }

    fn server(&self) -> Arc<MediaServer> {
        self.state.server.get_or_init(|| Arc::new(MediaServer::new(PORT, Box::new(encode::mp3)))).clone()
    }

    /// Look around for a few seconds. Only the "Play On" menu does this.
    pub fn discover(&self) {
        if self.state.scanning.replace(true) {
            return;
        }
        #[cfg(unix)]
        let airplay = owntone::find().is_some();
        #[cfg(not(unix))]
        let airplay = false;
        let (state, events) = (self.state.clone(), self.events.clone());
        glib::spawn_future_local(async move {
            if let Ok(found) = gio::spawn_blocking(move || find::devices(airplay)).await {
                state.devices.replace(found);
            }
            state.scanning.set(false);
            events.emit(&Event::Devices);
        });
    }

    /// Answer to the question for the code. None gives up.
    pub fn submit_code(&self, code: Option<String>) {
        if let Some(wait) = self.state.code.take() {
            let _ = wait.send(code);
        }
    }

    /// `ask_code` is called if the device wants to be paired; `submit_code` answers. An error is a text for the listener.
    pub async fn connect(&self, device: Device, ask_code: impl FnOnce()) -> Result<Connected, String> {
        let name = device.name.clone();
        self.state.connecting.replace(Some(name.clone()));
        self.events.emit(&Event::Devices);
        let result = self.make(&device, ask_code).await;
        // a second click may have started another one
        if self.connecting().as_ref() == Some(&name) {
            self.state.connecting.take();
        }
        self.events.emit(&Event::Devices);
        result.map_err(|e| {
            log::warn!("cannot connect to {name}: {e}");
            format!("{name}: {e}")
        })
    }

    async fn make(&self, device: &Device, ask_code: impl FnOnce()) -> Result<Connected, String> {
        #[cfg(unix)]
        if let Kind::AirPlay { id, .. } = &device.kind {
            return self.make_airplay(device, id, ask_code).await;
        }
        drop(ask_code);
        let (server, d) = (self.server(), device.clone());
        let work = gio::spawn_blocking(move || {
            let (host, s) = (d.host.clone(), server.clone());
            let session = match d.kind {
                Kind::Chromecast { port } => {
                    Session::connect(&d.name, &d.host, server, true, move || Chromecast::new(&host, port))
                }
                Kind::Roku { .. } => Session::connect(&d.name, &d.host, server, false, move || Roku::new(host, s)),
                Kind::Dlna { control, volume } => {
                    Session::connect(&d.name, &d.host, server, false, move || Dlna::new(control, volume))
                }
                Kind::AirPlay { .. } => Err("AirPlay isn't available here".into()),
            };
            session.map(|s| Made::Session(Box::new(s)))
        });
        match work.await.map_err(|_| "something went wrong")?? {
            Made::Session(s) => Ok(Connected::Session(Rc::new(*s))),
            #[cfg(unix)]
            Made::AirPlay { .. } => Err("AirPlay isn't available here".into()),
        }
    }

    #[cfg(unix)]
    async fn make_airplay(&self, device: &Device, id: &str, ask_code: impl FnOnce()) -> Result<Connected, String> {
        let (code, answer) = std::sync::mpsc::channel();
        self.state.code.replace(Some(code));
        let (needed, need) = async_channel::bounded(1);
        let (o, d, id) = (self.owntone.clone(), device.clone(), id.to_string());
        let work = gio::spawn_blocking(move || airplay(&o, &d, &id, needed, &answer));
        if need.recv().await.is_ok() {
            ask_code();
        }
        let made = work.await.map_err(|_| "something went wrong")?;
        self.state.code.take();
        match made? {
            Made::AirPlay { speaker, round } => {
                let output = super::airplay::AirPlay::new(&device.name, speaker, self.owntone.clone(), round);
                Ok(Connected::Output(output.map_err(|e| e.to_string())?))
            }
            Made::Session(_) => Err("something went wrong".into()),
        }
    }

    /// Commands that open the ways AirPlay needs, if they are closed.
    pub fn airplay_fixes(&self) -> Vec<String> {
        let mut out = Vec::new();
        #[cfg(unix)]
        {
            if owntone::no_exact_clock() {
                out.push("sudo setcap cap_net_bind_service=+ep /usr/bin/owntone".into());
            }
            if owntone::firewall_in_the_way() {
                let rule = |ports| format!("sudo ufw allow from 192.168.0.0/16 to any port {ports} proto udp");
                out.push(format!("{} && {}", rule("6001:6002"), rule("319:320")));
            }
        }
        out
    }

    /// Whether a device has asked for the book since then.
    pub fn asked_since(&self, time: Instant) -> bool {
        self.server().last_request().is_some_and(|t| t >= time)
    }

    pub fn port(&self) -> u16 {
        self.server().port()
    }

    /// `session`: what played last. It gets a moment to tell the device to stop.
    pub fn shutdown(&self, session: Option<&Session>) {
        self.submit_code(None);
        if let Some(s) = session {
            s.wait_for_end(Duration::from_secs(3));
        }
        #[cfg(unix)]
        self.owntone.stop();
        if let Some(s) = self.state.server.get() {
            s.close();
        }
    }
}

/// Pair if needed, then start OwnTone and let it play on this device.
#[cfg(unix)]
fn airplay(
    owntone: &OwnTone,
    device: &Device,
    id: &str,
    need_code: async_channel::Sender<()>,
    answer: &std::sync::mpsc::Receiver<Option<String>>,
) -> Result<Made, String> {
    let speaker = pairing::speaker_id(id).ok_or("it doesn't say who it is")?;
    if !pairing::load(owntone.pairings())?.contains_key(id) {
        let begun = pairing::Pairing::begin(&device.host, pairing::PORT)?; // the TV shows a code now
        let _ = need_code.send_blocking(());
        let code = answer.recv_timeout(Duration::from_secs(300)).ok().flatten().ok_or("Pairing cancelled")?;
        let paired = begun.finish(&code)?;
        pairing::save(owntone.pairings(), id, &device.name, &paired.auth_key)?;
        log::info!("paired with an AirPlay device");
    }
    drop(need_code); // no code needed (any more)
    owntone.stop(); // it reads the keys when it starts
    owntone.start().map_err(|e| e.to_string())?;
    let round = owntone.round();
    if let Err(e) = owntone.play_on(speaker, &device.name) {
        owntone.stop();
        return Err(e.to_string());
    }
    Ok(Made::AirPlay { speaker, round })
}
