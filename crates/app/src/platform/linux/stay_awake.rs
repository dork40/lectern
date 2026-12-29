//! No suspend while a book plays: a lock held at systemd-logind.
use gtk::glib::{self, prelude::*};
use gtk::{gio, gio::prelude::*};
use std::cell::RefCell;
use std::os::fd::OwnedFd;

#[derive(Default)]
pub struct StayAwake {
    lock: RefCell<Option<OwnedFd>>,
}

fn take() -> Result<OwnedFd, glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    let (reply, fds) = bus.call_with_unix_fd_list_sync(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "Inhibit",
        Some(&("sleep", "Lectern", "Playing an audiobook", "block").to_variant()),
        Some(glib::VariantTy::new("(h)").map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()))?),
        gio::DBusCallFlags::NONE,
        3000,
        gio::UnixFDList::NONE,
        gio::Cancellable::NONE,
    )?;
    let index = reply.child_value(0).get::<glib::variant::Handle>().map_or(0, |h| h.0);
    fds.ok_or_else(|| glib::Error::new(gio::IOErrorEnum::Failed, "no lock in the answer"))?.get(index)
}

impl StayAwake {
    pub fn set(&self, on: bool) {
        let held = self.lock.borrow().is_some();
        if on && !held {
            match take() {
                Ok(fd) => drop(self.lock.replace(Some(fd))),
                Err(e) => log::info!("cannot keep the computer awake: {}", e.message()),
            }
        } else if !on {
            self.lock.take();
        }
    }
}
