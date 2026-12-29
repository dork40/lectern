//! What the listener's desktop has to do with: screen and keyboard light, staying awake, other programs, starting twice.
use super::*;
use desktop::{called, calls, forget, service};
use gtk::glib::Variant;
use std::process::{Child, Command};

const LIGHT: &str = r#"<node><interface name="org.freedesktop.UPower.KbdBacklight">
<method name="GetMaxBrightness"><arg direction="out" type="i"/></method>
<method name="GetBrightness"><arg direction="out" type="i"/></method>
<method name="SetBrightness"><arg direction="in" type="i"/></method></interface></node>"#;

fn keyboard_light() {
    service("SYSTEM", "org.freedesktop.UPower", "/org/freedesktop/UPower/KbdBacklight", LIGHT, |method, _| {
        match method {
            "GetMaxBrightness" => Some((3i32,).to_variant()),
            "GetBrightness" => Some((2i32,).to_variant()),
            _ => None,
        }
    });
}

fn action(app: &Lectern, name: &str) {
    gtk::prelude::ActionGroupExt::activate_action(&app.gtk, name, None);
}

/// The runner puts a stand-in for hyprctl in front of the real one.
fn hyprland(lua: bool) {
    let folder = PathBuf::from(std::env::var_os("LECTERN_TEST_HYPRCTL").unwrap());
    let log = folder.join("log");
    let ask = move |what: &str| std::fs::read_to_string(&log).unwrap_or_default().contains(what);
    keyboard_light();
    scanned();
    with_app(&[], move |app, _| async move {
        assert!(app.screen.available());
        action(&app, "screen-off");
        let off = if lua { "dispatch hl.dsp.dpms({ action = \"off\" })" } else { "dispatch dpms off" };
        until("a dark screen", || ask(off)).await;
        assert!(called("SetBrightness(0,)"), "{:?}", calls());
        let wake = if lua { "key_press_enables_dpms = true" } else { "keyword misc:key_press_enables_dpms true" };
        assert!(ask(wake));
        pause(1200).await;
        assert!(!called("SetBrightness(2,)"), "still dark");
        app.screen.user_active(); // a stray pointer event isn't somebody at the mouse
        assert!(!called("SetBrightness(2,)"));
        std::fs::write(folder.join("on"), "").unwrap(); // a key was pressed
        until("the keyboard light", || called("SetBrightness(2,)")).await;
        let back = if lua { "key_press_enables_dpms = false" } else { "keyword misc:key_press_enables_dpms false" };
        assert!(ask(back), "the listener's own setting again");
    });
}

pub fn screen_off_on_hyprland() {
    hyprland(false);
}

pub fn screen_off_on_hyprland_with_lua() {
    hyprland(true);
}

pub fn screen_off_on_gnome() {
    let mode = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let m = mode.clone();
    let xml = r#"<node><interface name="org.gnome.Mutter.DisplayConfig">
<property name="PowerSaveMode" type="i" access="readwrite"/></interface></node>"#;
    service("SESSION", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", xml, move |_, value| {
        if let Some(v) = value.get::<i32>() {
            m.store(v, std::sync::atomic::Ordering::SeqCst);
        }
        Some(m.load(std::sync::atomic::Ordering::SeqCst).to_variant())
    });
    keyboard_light();
    let db = scanned();
    db.set_setting("sleep_end_screen_off", &json!(true)).unwrap();
    with_app(&[], move |app, _| async move {
        // at the end of the sleep timer
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(50.0), true);
        app.sleep.start_seconds(1);
        until("a dark screen", || called("PowerSaveMode=3")).await;
        until("a dark keyboard", || called("SetBrightness(0,)")).await;
        pause(1200).await;
        assert!(!called("SetBrightness(2,)"));
        mode.store(0, std::sync::atomic::Ordering::SeqCst); // GNOME wakes up by itself
        until("the keyboard light", || called("SetBrightness(2,)")).await;
        // the light also comes back when Lectern is quit in the dark
        forget();
        action(&app, "screen-off");
        until("a dark keyboard", || called("SetBrightness(0,)")).await;
    });
    until_now("the light after quitting", || called("SetBrightness(2,)"));
}

pub fn screen_off_on_plasma() {
    let xml = r#"<node><interface name="org.kde.kglobalaccel.Component">
<method name="invokeShortcut"><arg direction="in" type="s"/></method></interface></node>"#;
    service("SESSION", "org.kde.kglobalaccel", "/component/org_kde_powerdevil", xml, |_, _| None);
    keyboard_light();
    scanned();
    with_app(&[], |app, w| async move {
        action(&app, "screen-off");
        until("a dark screen", || called("invokeShortcut('Turn Off Screen',)")).await;
        pause(700).await;
        assert!(!called("SetBrightness(2,)"));
        let none = gdk::ModifierType::empty();
        w.on_key(gdk::Key::a, none); // Plasma can't be asked, but a key in the window says it
        until("the keyboard light", || called("SetBrightness(2,)")).await;
    });
}

pub fn no_suspend_while_playing() {
    let xml = r#"<node><interface name="org.freedesktop.login1.Manager"><method name="Inhibit">
<arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="in" type="s"/>
<arg direction="out" type="h"/></method></interface></node>"#;
    service("SYSTEM", "org.freedesktop.login1", "/org/freedesktop/login1", xml, |_, _| None);
    scanned();
    with_app(&[], |app, _| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), None, false);
        assert!(!called("Inhibit"));
        app.player.play();
        assert!(called("Inhibit('sleep', 'Lectern', 'Playing an audiobook', 'block')"), "{:?}", calls());
        pause(500).await;
        assert!(!called("released"));
        app.player.pause();
        until("the lock to be gone", || called("released")).await;
        app.player.play();
    });
    let locks = || calls().iter().filter(|c| *c == "released").count();
    until_now("no lock after quitting", || locks() == 2);
}

pub fn opens_the_folder() {
    let xml = r#"<node><interface name="org.freedesktop.FileManager1"><method name="ShowItems">
<arg direction="in" type="as"/><arg direction="in" type="s"/></method></interface></node>"#;
    service("SESSION", "org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", xml, |_, _| None);
    // the program for folders
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let (data, seen) = (PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap()), home.join("seen"));
    std::fs::create_dir_all(data.join("applications")).unwrap();
    let script = home.join("files.sh");
    std::fs::write(&script, format!("echo \"$1\" >>{}\n", seen.display())).unwrap();
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Files\nExec=sh {} %f\nMimeType=inode/directory;\n",
        script.display()
    );
    std::fs::write(data.join("applications/files.desktop"), entry).unwrap();
    std::fs::write(
        data.join("applications/mimeapps.list"),
        "[Default Applications]\ninode/directory=files.desktop\n",
    )
    .unwrap();
    scanned();
    with_app(&[], move |app, w| async move {
        let open = |b: &Book| w.window.lookup_action("open-folder").unwrap().activate(Some(&b.id.to_variant()));
        let file = find(&app.db, "Small Hours");
        open(&file);
        until("the file in its folder", || called("Penny%20Arden%20-%20Small%20Hours.flac")).await;
        let book = find(&app.db, "Lantern Keeper");
        open(&book);
        let path = || std::fs::read_to_string(&seen).unwrap_or_default().trim().to_string();
        until("the folder", || path() == book.path).await;
    });
}

// ----------------------------------------------------- the program from outside
fn start(args: &[&str]) -> Child {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lectern"));
    c.args(args).env_remove("LECTERN_NON_UNIQUE").spawn().unwrap()
}

fn bus(name: &str, path: &str, method: &str, args: Option<Variant>) -> Option<Variant> {
    let line = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
    let (interface, method) = method.rsplit_once('.').unwrap();
    let (flags, none) = (gio::DBusCallFlags::NONE, gio::Cancellable::NONE);
    line.call_sync(Some(name), path, interface, method, args.as_ref(), None, flags, 3000, none).ok()
}

const APP: &str = "io.github.dork40.Lectern";
const PATH: &str = "/io/github/dork40/Lectern";

fn there() -> bool {
    let args = (APP,).to_variant();
    let answer =
        bus("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus.NameHasOwner", Some(args));
    answer.is_some_and(|a| a.child_value(0).get() == Some(true))
}

fn has_window() -> bool {
    let about = bus(APP, PATH, "org.freedesktop.DBus.Introspectable.Introspect", None);
    about.is_some_and(|a| a.child_value(0).str().unwrap().contains("window"))
}

fn media(method: &str, args: Option<Variant>) -> Option<Variant> {
    bus("org.mpris.MediaPlayer2.lectern", "/org/mpris/MediaPlayer2", method, args)
}

fn root(property: &str) -> Variant {
    let args = ("org.mpris.MediaPlayer2", property).to_variant();
    let v = media("org.freedesktop.DBus.Properties.Get", Some(args)).unwrap();
    v.child_value(0).as_variant().unwrap()
}

fn ends(mut c: Child) -> std::process::ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = c.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > Duration::from_secs(10) {
            c.kill().unwrap();
            panic!("it doesn't end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn second_start_and_command_line() {
    drop(scanned());
    let help = Command::new(env!("CARGO_BIN_EXE_lectern")).arg("--help-gapplication").output().unwrap();
    assert!(help.status.success() && String::from_utf8_lossy(&help.stdout).contains("--gapplication-service"));
    // started by the desktop for later: no window yet
    let first = start(&["--gapplication-service"]);
    until_now("the program", there);
    assert!(!has_window());
    assert!(ends(start(&[])).success());
    until_now("the window of the first one", has_window);
    let file = books().join("Penny Arden - Small Hours.flac");
    assert!(ends(start(&[file.to_str().unwrap()])).success());
    let playing = || {
        let args = ("org.mpris.MediaPlayer2.Player", "PlaybackStatus").to_variant();
        let v = media("org.freedesktop.DBus.Properties.Get", Some(args))?;
        v.child_value(0).as_variant()?.str().map(str::to_string)
    };
    until_now("the book", || playing().as_deref() == Some("Playing"));
    assert_eq!((root("Identity").str(), root("DesktopEntry").str()), (Some("Lectern"), Some(APP)));
    assert_eq!((root("CanRaise").get(), root("CanQuit").get()), (Some(true), Some(true)));
    assert!(media("org.mpris.MediaPlayer2.Raise", None).is_some() && has_window());
    assert!(media("org.mpris.MediaPlayer2.Quit", None).is_some());
    assert!(ends(first).success());
    assert!(!there());
    // quitting this way saves the place too
    let db = db();
    assert_eq!(db.setting("last_book"), json!(find(&db, "Small Hours").id));
}

pub fn without_a_display() {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lectern"));
    let c =
        c.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY").stderr(std::process::Stdio::piped()).spawn().unwrap();
    let out = c.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(!text.contains("panicked"), "{text}");
}

/// Uses GTK's own display for browsers: the X server here has no window manager that could maximize.
pub fn maximized_is_kept() {
    let db = scanned();
    db.set_setting("window_maximized", &json!(true)).unwrap();
    db.set_setting("window_size", &json!([800, 600])).unwrap();
    with_app(&[], |app, w| async move {
        until("a large window", || w.window.is_maximized()).await;
        app.play_book(&find(&app.db, "Quiet Orbit"), None, true); // so that closing only hides it
        w.window.close();
        assert_eq!((app.setting("window_maximized"), app.setting("window_size")), (json!(true), json!([800, 600])));
        app.gtk.activate();
        w.window.unmaximize();
        until("the usual size", || !w.window.is_maximized()).await;
        w.window.close();
        assert_eq!(app.setting("window_maximized"), json!(false));
    });
}
