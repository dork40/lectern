//! MPRIS: media keys, desktop widgets and playerctl. Tracks are chapters, so Next and Previous go by chapter, and
//! place and length are those of the current one.
use crate::app::Lectern;
use crate::events::Event;
use gtk::glib::{self, Variant, prelude::*};
use gtk::{gio, gio::prelude::*};
use lectern_core::consts::{APP_ID, APP_NAME, APP_SLUG};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";
const US: f64 = 1e6;

type Registered = Rc<RefCell<Option<(gio::DBusConnection, Vec<gio::RegistrationId>)>>>;

pub struct MediaKeys {
    registered: Registered,
    owner: RefCell<Option<gio::OwnerId>>,
}

/// Instances for tests get their own name, so nothing takes them for the listener's player.
fn bus_name() -> String {
    let test = ["LECTERN_NON_UNIQUE", "LECTERN_SCREENSHOT"].iter().any(|v| std::env::var_os(v).is_some());
    let suffix = if test { format!(".test{}", std::process::id()) } else { String::new() };
    format!("{ROOT}.{APP_SLUG}{suffix}")
}

/// Start and end of the current chapter, or of the book if it has none.
fn bounds(app: &Lectern) -> (f64, f64) {
    app.player.chapter().map_or((0.0, app.player.duration()), |c| (c.start, c.end))
}

fn track_id(app: &Lectern) -> String {
    match app.player.book() {
        Some(b) => format!("/app/lectern/Lectern/book{}/chapter{}", b.id, app.player.chapter_index().unwrap_or(0)),
        None => format!("{PATH}/TrackList/NoTrack"),
    }
}

fn path_variant(path: &str) -> Variant {
    glib::variant::ObjectPath::try_from(path).map_or_else(|_| "/".to_variant(), |p| p.to_variant())
}

fn metadata(app: &Lectern) -> Variant {
    let d = glib::VariantDict::new(None);
    d.insert_value("mpris:trackid", &path_variant(&track_id(app)));
    if let Some(b) = app.player.book() {
        let (start, end) = bounds(app);
        let several = b.chapters.len() > 1;
        let title = app.player.chapter().filter(|_| several).map_or_else(|| b.title.clone(), |c| c.title);
        d.insert("mpris:length", ((end - start) * US) as i64);
        d.insert("xesam:title", title);
        d.insert("xesam:album", &b.title);
        let artists: Vec<&str> = Some(b.author.as_str()).filter(|a| !a.is_empty()).into_iter().collect();
        d.insert("xesam:artist", artists);
        d.insert("xesam:genre", vec!["Audiobook"]);
        if let Some(c) = &b.cover_path {
            d.insert("mpris:artUrl", gio::File::for_path(c).uri().as_str());
        }
        if several {
            d.insert("xesam:trackNumber", app.player.chapter_index().map_or(0, |i| i as i32 + 1));
        }
    }
    d.end()
}

fn value(app: &Lectern, name: &str) -> Option<Variant> {
    let p = &app.player;
    let loaded = p.book().is_some();
    Some(match name {
        "CanQuit" | "CanRaise" | "CanControl" => true.to_variant(),
        "HasTrackList" | "Shuffle" => false.to_variant(),
        "Identity" => APP_NAME.to_variant(),
        "DesktopEntry" => APP_ID.to_variant(),
        "SupportedUriSchemes" => vec!["file"].to_variant(),
        "SupportedMimeTypes" => {
            vec!["audio/mpeg", "audio/mp4", "audio/x-m4b", "audio/ogg", "audio/opus", "audio/flac"].to_variant()
        }
        "PlaybackStatus" => match (p.playing(), loaded) {
            (true, _) => "Playing",
            (false, true) => "Paused",
            (false, false) => "Stopped",
        }
        .to_variant(),
        "LoopStatus" => "None".to_variant(),
        "Rate" => p.rate().to_variant(),
        "Metadata" => metadata(app),
        "Volume" => p.volume().to_variant(),
        "Position" => (((p.position() - bounds(app).0).max(0.0) * US) as i64).to_variant(),
        "MinimumRate" => 0.5f64.to_variant(),
        "MaximumRate" => 3.0f64.to_variant(),
        "CanGoNext" => {
            let next = p.chapter_index().map_or(0, |i| i + 1);
            p.book().is_some_and(|b| next < b.chapters.len()).to_variant()
        }
        "CanGoPrevious" | "CanPlay" | "CanPause" | "CanSeek" => loaded.to_variant(),
        _ => return None,
    })
}

fn call(app: &Rc<Lectern>, method: &str, args: &Variant) {
    let p = &app.player;
    let loaded = p.book().is_some();
    match method {
        "Raise" => app.gtk.activate(),
        "Quit" => app.gtk.quit(),
        "PlayPause" => app.toggle(),
        "Play" if loaded => p.play(),
        "Play" => app.resume_last(),
        "Pause" | "Stop" => p.pause(),
        "Next" => p.next_chapter(),
        "Previous" => p.previous_chapter(),
        "Seek" => {
            if let Some((by,)) = args.get::<(i64,)>() {
                p.skip(by as f64 / US);
            }
        }
        "SetPosition" => {
            let track = args.child_value(0).str().map(str::to_string);
            if let (Some(to), true) = (args.child_value(1).get::<i64>(), track == Some(track_id(app))) {
                p.seek(bounds(app).0 + to as f64 / US);
            }
        }
        _ => {}
    }
}

impl MediaKeys {
    pub fn new(app: Weak<Lectern>) -> Self {
        let registered = Registered::default();
        let r = registered.clone();
        let owner = gio::bus_own_name(
            gio::BusType::Session,
            &bus_name(),
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| {
                let Ok(node) = gio::DBusNodeInfo::for_xml(include_str!("mpris.xml")) else { return };
                let mut ids = Vec::new();
                for name in [ROOT, PLAYER] {
                    let Some(iface) = node.lookup_interface(name) else { continue };
                    let (a, b, c) = (app.clone(), app.clone(), app.clone());
                    let done = conn
                        .register_object(PATH, &iface)
                        .method_call(move |_, _, _, _, method, args, invocation| {
                            if let Some(app) = a.upgrade() {
                                call(&app, method, &args);
                            }
                            invocation.return_value(None);
                        })
                        .property(move |_, _, _, _, name| {
                            b.upgrade().and_then(|app| value(&app, name)).unwrap_or_else(|| false.to_variant())
                        })
                        .set_property(move |conn, _, _, _, name, v| {
                            if let (Some(app), Some(v)) = (c.upgrade(), v.get::<f64>()) {
                                match name {
                                    "Rate" => app.player.set_rate(v),
                                    "Volume" => {
                                        app.player.set_volume(v);
                                        changed(&conn, &app, &["Volume"]);
                                    }
                                    _ => {}
                                }
                            }
                            true
                        })
                        .build();
                    match done {
                        Ok(id) => ids.push(id),
                        Err(e) => log::warn!("no media keys: {}", e.message()),
                    }
                }
                r.replace(Some((conn, ids)));
            },
            |_, _| {},
            |_, _| log::warn!("could not own MPRIS bus name"),
        );
        Self { registered, owner: RefCell::new(Some(owner)) }
    }

    pub fn on_event(&self, app: &Lectern, event: &Event) {
        let registered = self.registered.borrow();
        let Some((conn, _)) = registered.as_ref() else { return };
        match event {
            Event::State => changed(conn, app, &["PlaybackStatus", "CanPlay", "CanPause", "CanSeek"]),
            Event::Book | Event::Chapter => changed(conn, app, &["Metadata", "CanGoNext", "CanGoPrevious"]),
            Event::Rate => changed(conn, app, &["Rate"]),
            Event::Seeked(pos) => {
                let place = ((pos - bounds(app).0).max(0.0) * US) as i64;
                let _ = conn.emit_signal(None, PATH, PLAYER, "Seeked", Some(&(place,).to_variant()));
            }
            _ => {}
        }
    }

    pub fn close(&self) {
        if let Some((conn, ids)) = self.registered.take() {
            for id in ids {
                let _ = conn.unregister_object(id);
            }
        }
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner);
        }
    }
}

fn changed(conn: &gio::DBusConnection, app: &Lectern, names: &[&str]) {
    let values = glib::VariantDict::new(None);
    for n in names {
        if let Some(v) = value(app, n) {
            values.insert_value(n, &v);
        }
    }
    let args = Variant::tuple_from_iter([PLAYER.to_variant(), values.end(), Vec::<String>::new().to_variant()]);
    let _ = conn.emit_signal(None, PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged", Some(&args));
}
