//! Lectern's window and sound.
pub mod app;
mod audiofx;
pub mod cast;
pub mod events;
pub mod logging;
mod platform;
pub mod player;
mod sleep;
pub mod ui;
mod watcher;

/// Where they are, whatever the application ID is.
pub const RESOURCES: &str = "/io/github/dork40/Lectern";

/// The style sheet and icons are inside the program.
pub fn load_resources() {
    if let Err(e) = gtk::gio::resources_register_include!("lectern.gresource") {
        log::error!("cannot load the style and icons: {e}");
    }
}
