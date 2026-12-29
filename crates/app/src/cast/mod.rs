//! Playing on other devices.
//!
//! Chromecast, Roku and DLNA fetch the book from Lectern's own server and are told what to do; a `Session` stands in for
//! the player here then. AirPlay is different: the player goes on, and its sound goes to the device (an `Output`).
#[cfg(unix)]
mod airplay;
mod chromecast;
mod encode;
mod manager;
mod renderers;
mod session;

pub use manager::{Casting, Connected};
pub use session::{Loaded, Session, State, Status};

use crate::player::Player;
use std::rc::Rc;

/// Takes the finished sound of the player here to another device.
pub trait Output {
    fn name(&self) -> &str;
    fn sink(&self) -> Result<gst::Element, gst::glib::Error>;
    /// Seconds between the sound made here and what is heard there.
    fn latency(&self) -> f64;
    /// Called once, when the player uses it.
    fn attach(self: Rc<Self>, player: &Rc<Player>);
    fn alive(&self) -> bool;
    fn on_play(&self);
    fn on_pause(&self);
    fn on_seek(&self);
    fn set_fade(&self, level: f64);
    fn stop(&self);
}
