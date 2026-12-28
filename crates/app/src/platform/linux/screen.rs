//! Turns the screen and the keyboard light off until the keyboard or mouse is used.
//!
//! Keyboard light: UPower. Screen: Hyprland (dpms; waking by key and mouse is switched on just for this), GNOME (Mutter's
//! PowerSaveMode) and KDE Plasma (PowerDevil's "Turn Off Screen"); the last two wake up by themselves.
use gtk::gio;
use gtk::glib::{self, prelude::*};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Lets the click that turned it off finish, so it doesn't wake the screen.
const OFF_DELAY: Duration = Duration::from_millis(800);
const POLL: Duration = Duration::from_millis(500);

fn run(args: &[&str]) -> String {
    let go = || -> std::io::Result<String> {
        let mut child =
            Command::new(args[0]).args(&args[1..]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_secs(3) {
                child.kill()?;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        Ok(String::from_utf8_lossy(&child.wait_with_output()?.stdout).trim().to_string())
    };
    go().unwrap_or_else(|e| {
        log::info!("{} failed: {e}", args[0]);
        String::new()
    })
}

fn hyprctl(args: &[&str]) -> Value {
    serde_json::from_str(&run(&[&["hyprctl", "-j"], args].concat())).unwrap_or_default()
}

const WAKE_OPTIONS: [&str; 2] = ["misc:key_press_enables_dpms", "misc:mouse_move_enables_dpms"];

enum Screen {
    /// `lua`: the configuration is written in Lua, which takes other commands.
    Hyprland {
        lua: bool,
        saved: RefCell<Vec<(&'static str, bool)>>,
    },
    Gnome(gio::DBusConnection),
    Kde,
}

const MUTTER: &str = "org.gnome.Mutter.DisplayConfig";
const MUTTER_PATH: &str = "/org/gnome/Mutter/DisplayConfig";

impl Screen {
    fn detect() -> Option<Self> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        let there = |name: &str| glib::find_program_in_path(name).is_some();
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|v| !v.is_empty()) && there("hyprctl") {
            // a Lua statement without effect tells the two apart
            let lua = run(&["hyprctl", "eval", "local _ = 1"]) == "ok";
            return Some(Self::Hyprland { lua, saved: RefCell::default() });
        }
        if desktop.contains("gnome")
            && let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        {
            let s = Self::Gnome(bus);
            if s.power_save().is_some() {
                return Some(s);
            }
        }
        (desktop.contains("kde") && there("gdbus")).then_some(Self::Kde)
    }

    fn set_option(lua: bool, option: &str, on: bool) {
        match option.split_once(':') {
            Some((section, key)) if lua => {
                run(&["hyprctl", "eval", &format!("hl.config({{ {section} = {{ {key} = {on} }} }})")]);
            }
            _ => drop(run(&["hyprctl", "keyword", option, &on.to_string()])),
        }
    }

    fn mutter(bus: &gio::DBusConnection, method: &str, args: &glib::Variant) -> Option<glib::Variant> {
        bus.call_sync(
            Some(MUTTER),
            MUTTER_PATH,
            "org.freedesktop.DBus.Properties",
            method,
            Some(args),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .ok()
    }

    fn power_save(&self) -> Option<i32> {
        let Self::Gnome(bus) = self else { return None };
        Self::mutter(bus, "Get", &(MUTTER, "PowerSaveMode").to_variant())?.child_value(0).as_variant()?.get()
    }

    fn off(&self) {
        match self {
            Self::Hyprland { lua, saved } => {
                let on = |o: &str| {
                    let v = hyprctl(&["getoption", o]);
                    v["bool"].as_bool().unwrap_or_else(|| v["int"].as_i64().unwrap_or(0) != 0)
                };
                saved.replace(WAKE_OPTIONS.iter().map(|o| (*o, on(o))).collect());
                WAKE_OPTIONS.iter().for_each(|o| Self::set_option(*lua, o, true));
                if *lua {
                    run(&["hyprctl", "dispatch", "hl.dsp.dpms({ action = \"off\" })"]);
                } else {
                    run(&["hyprctl", "dispatch", "dpms", "off"]);
                }
            }
            Self::Gnome(bus) => {
                Self::mutter(bus, "Set", &(MUTTER, "PowerSaveMode", 3i32.to_variant()).to_variant());
            }
            Self::Kde => {
                let (dest, path) = ("org.kde.kglobalaccel", "/component/org_kde_powerdevil");
                let method = "org.kde.kglobalaccel.Component.invokeShortcut";
                run(&[
                    "gdbus",
                    "call",
                    "--session",
                    "--dest",
                    dest,
                    "--object-path",
                    path,
                    "--method",
                    method,
                    "Turn Off Screen",
                ]);
            }
        }
    }

    fn is_off(&self) -> bool {
        match self {
            Self::Hyprland { .. } => {
                let monitors = hyprctl(&["monitors"]);
                monitors.as_array().is_some_and(|m| m.iter().any(|m| m["dpmsStatus"] == Value::Bool(false)))
            }
            Self::Gnome(_) => self.power_save().is_some_and(|m| m != 0),
            Self::Kde => true,
        }
    }

    fn woke(&self) {
        if let Self::Hyprland { lua, saved } = self {
            saved.take().into_iter().for_each(|(o, on)| Self::set_option(*lua, o, on));
        }
    }
}

struct Keyboard {
    bus: Option<gio::DBusConnection>,
    saved: Cell<Option<i32>>,
}

impl Keyboard {
    fn call(
        bus: &gio::DBusConnection,
        method: &str,
        args: Option<&glib::Variant>,
    ) -> Result<glib::Variant, glib::Error> {
        bus.call_sync(
            Some("org.freedesktop.UPower"),
            "/org/freedesktop/UPower/KbdBacklight",
            "org.freedesktop.UPower.KbdBacklight",
            method,
            args,
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
    }

    fn new() -> Self {
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok();
        let max = |b: &gio::DBusConnection| Self::call(b, "GetMaxBrightness", None).ok()?.child_value(0).get::<i32>();
        Self { bus: bus.filter(|b| max(b).is_some_and(|m| m > 0)), saved: Cell::new(None) }
    }

    fn set(bus: &gio::DBusConnection, level: i32) {
        if let Err(e) = Self::call(bus, "SetBrightness", Some(&(level,).to_variant())) {
            log::warn!("cannot set the keyboard light: {}", e.message());
        }
    }

    fn off(&self) {
        let Some(bus) = &self.bus else { return };
        let level = Self::call(bus, "GetBrightness", None).ok().and_then(|v| v.child_value(0).get::<i32>());
        if let Some(l) = level.filter(|l| *l > 0) {
            self.saved.set(Some(l));
        }
        Self::set(bus, 0);
    }

    fn restore(&self) {
        if let (Some(bus), Some(level)) = (&self.bus, self.saved.take()) {
            Self::set(bus, level);
        }
    }
}

pub struct ScreenControl {
    screen: Option<Screen>,
    keyboard: Keyboard,
    off: Cell<bool>,
    poll: RefCell<Option<glib::SourceId>>,
}

impl Default for ScreenControl {
    fn default() -> Self {
        Self { screen: Screen::detect(), keyboard: Keyboard::new(), off: Cell::new(false), poll: RefCell::default() }
    }
}

impl ScreenControl {
    pub fn available(&self) -> bool {
        self.screen.is_some() || self.keyboard.bus.is_some()
    }

    pub fn turn_off(self: &Rc<Self>) {
        if self.off.get() || !self.available() {
            return;
        }
        self.off.set(true);
        let me = self.clone();
        glib::timeout_add_local_once(OFF_DELAY, move || {
            if !me.off.get() {
                return; // Lectern is about to quit
            }
            log::info!("turning screen and keyboard light off");
            me.keyboard.off();
            if let Some(s) = &me.screen {
                s.off();
            }
            let watch = Rc::downgrade(&me);
            let id = glib::timeout_add_local(POLL, move || {
                let Some(me) = watch.upgrade() else { return glib::ControlFlow::Break };
                if !me.detects_wake() || me.screen.as_ref().is_some_and(Screen::is_off) {
                    return glib::ControlFlow::Continue;
                }
                me.poll.take();
                me.woke();
                glib::ControlFlow::Break
            });
            me.poll.replace(Some(id));
        });
    }

    fn detects_wake(&self) -> bool {
        !matches!(self.screen, None | Some(Screen::Kde))
    }

    /// Input in Lectern's window. It counts only where the desktop can't be asked: turning the screen off sends the
    /// window a stray pointer event.
    pub fn user_active(&self) {
        if self.off.get() && !self.detects_wake() && self.poll.borrow().is_some() {
            self.restore_now();
        }
    }

    /// Everything back on, also when Lectern quits.
    pub fn restore_now(&self) {
        if let Some(id) = self.poll.take() {
            id.remove();
        }
        if self.off.get() {
            self.woke();
        }
    }

    fn woke(&self) {
        log::info!("screen woke up; restoring keyboard light");
        self.off.set(false);
        if let Some(s) = &self.screen {
            s.woke();
        }
        self.keyboard.restore();
    }
}
