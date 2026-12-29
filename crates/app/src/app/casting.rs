//! Playing on other devices: what the listener is asked and told.
use super::Lectern;
use crate::cast::Connected;
use adw::prelude::*;
use gtk::glib;
use lectern_core::cast::{Device, firewall_hint};
use std::rc::Rc;
use std::time::{Duration, Instant};

const COPY: Option<(&str, &str)> = Some(("Copy Fix", "app.copy-firewall-fix"));

impl Lectern {
    pub fn cast_to(self: &Rc<Self>, device: Device) {
        self.toast(&format!("Connecting to {}…", device.name));
        let app = self.clone();
        glib::spawn_future_local(async move {
            let name = device.name.clone();
            let a = app.clone();
            let result = app.cast.connect(device, move || a.ask_for_code(&name)).await;
            if app.window().is_none() {
                return; // Lectern was closed meanwhile
            }
            let done = result.and_then(|to| match to {
                Connected::Session(s) => {
                    app.player.start_session(s.clone());
                    app.toast(&format!("Playing on {}", s.name));
                    app.check_reachable(&s);
                    Ok(())
                }
                Connected::Output(o) => {
                    let name = o.name().to_string();
                    app.player.start_output(o).map_err(|e| format!("{name}: {e}"))?;
                    app.toast(&format!("Playing on {name}"));
                    app.check_timing();
                    Ok(())
                }
            });
            if let Err(text) = done {
                if app.player.output_dead() {
                    app.player.stop_casting(); // OwnTone was ended to reach the other device
                }
                app.toast(&text);
            }
        });
    }

    fn ask_for_code(self: &Rc<Self>, name: &str) {
        let Some(window) = self.window() else { return self.cast.submit_code(None) };
        let body = "Enter the 4-digit code shown on the TV. This is needed only once.";
        let dialog = adw::AlertDialog::new(Some(&format!("Pair With {name}")), Some(body));
        let entry = gtk::Entry::builder().placeholder_text("0000").max_length(4).activates_default(true);
        let entry = entry.input_purpose(gtk::InputPurpose::Digits).halign(gtk::Align::Center).width_chars(6);
        let entry = entry.css_classes(["title-2", "numeric"]).build();
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", "Cancel"), ("pair", "Pair")]);
        dialog.set_response_appearance("pair", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("pair"));
        let app = self.clone();
        dialog.connect_response(None, move |_, answer| {
            let code = entry.text().trim().to_string();
            let good = answer == "pair" && !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit());
            app.cast.submit_code(good.then_some(code));
        });
        dialog.present(Some(&window.window));
    }

    /// A device that never fetches the book is almost certainly kept out by a firewall.
    fn check_reachable(self: &Rc<Self>, session: &Rc<crate::cast::Session>) {
        let (app, session, start) = (Rc::downgrade(self), Rc::downgrade(session), Instant::now());
        glib::timeout_add_seconds_local_once(12, move || {
            let (Some(app), Some(s)) = (app.upgrade(), session.upgrade()) else { return };
            let current = app.player.remote().is_some_and(|r| Rc::ptr_eq(&r, &s));
            if !current || app.player.book().is_none() || app.cast.asked_since(start - Duration::from_secs(1)) {
                return;
            }
            let (name, port) = (&s.name, app.cast.port());
            let fix = firewall_hint(s.ip, port);
            match &fix {
                Some(_) => app.toast_with(
                    &format!("{name} can't reach this computer — your firewall blocks port {port}"),
                    COPY,
                ),
                None => app.toast(&format!("{name} can't reach this computer on port {port}")),
            }
            app.firewall_fix.replace(fix);
        });
    }

    fn check_timing(&self) {
        let fixes = self.cast.airplay_fixes();
        if !fixes.is_empty() {
            self.firewall_fix.replace(Some(fixes.join(" && ")));
            self.toast_with("AirPlay timing isn't set up — sound may be choppy or too fast", COPY);
        }
    }

    fn toast_with(&self, text: &str, button: Option<(&str, &str)>) {
        if let Some(w) = self.window() {
            w.toast(text, button);
        }
    }

    pub(super) fn copy_firewall_fix(&self) {
        if let (Some(fix), Some(w)) = (self.firewall_fix.borrow().as_ref(), self.window()) {
            w.window.clipboard().set_text(fix);
            self.toast("Command copied — paste it in a terminal, then try casting again");
        }
    }
}
