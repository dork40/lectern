//! Uses the real window. Does nothing under plain `cargo test`: tests/rust/run_window_tests.sh starts it on a private
//! display, with its own D-Bus and folders and without sound.
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use lectern::app::{Lectern, application};
use lectern::events::Event;
use lectern::ui::window::MainWindow;
use lectern_core::consts::Dirs;
use lectern_core::db::Database;
use lectern_core::models::Book;
use lectern_core::scanner::Scanner;
use serde_json::json;
use std::cell::Cell;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

type Test = (&'static str, fn());

macro_rules! tests {
    ($($name:ident),* $(,)?) => { const TESTS: &[Test] = &[$((stringify!($name), $name)),*]; };
}

tests!(
    plays_and_keeps_the_place,
    goes_on_with_the_next_file,
    chapters_and_undo,
    speed_and_effects_per_book,
    keyboard,
    sleep_timer_ends_with_pause_and_rewind,
    pause_ends_the_sleep_timer,
    bookmarks_in_the_window,
    search_filter_and_views,
    book_page_and_menu_actions,
    media_keys,
    closed_window_goes_on_playing,
    new_book_appears_by_itself,
    moved_book_is_followed,
    file_from_outside,
    missing_file_can_be_played_later,
    unreadable_library_is_reported_and_left_alone,
    signal_saves_the_place,
    finished_book,
    nothing_is_drawn_when_nothing_changes,
    fits_narrow_and_low_windows,
    goes_back_after_a_long_break,
    details_and_cover,
    settings_from_the_dialogs,
    missing_covers_are_fetched,
    find_cover_and_embed_it,
    details_into_the_files,
);

fn main() {
    let Some(books) = std::env::var_os("LECTERN_TEST_BOOKS").map(PathBuf::from) else { return };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, name] = &args[..]
        && flag == "--run"
    {
        // a panic inside a task would only end the task
        let report = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            report(info);
            std::process::exit(1);
        }));
        TESTS.iter().find(|t| t.0 == name).expect("a test of this name").1();
        return;
    }
    let covers = cover_stand_in(&books);
    // every test gets a process, folders and books of its own
    let mut failed = Vec::new();
    for (name, _) in TESTS.iter().filter(|t| args.is_empty() || args.iter().any(|a| t.0.contains(a.as_str()))) {
        let home = tempfile::tempdir().unwrap();
        let copy = home.path().join("books");
        let copied = std::process::Command::new("cp").arg("-r").arg(&books).arg(&copy).status().unwrap();
        assert!(copied.success());
        let start = Instant::now();
        let mut run = std::process::Command::new(std::env::current_exe().unwrap());
        run.args(["--run", name]).env("HOME", home.path()).env("LECTERN_TEST_BOOKS", &copy);
        run.env("LECTERN_COVER_SERVER", &covers);
        for (var, dir) in [("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("XDG_STATE_HOME", "state")] {
            run.env(var, home.path().join(dir));
        }
        let mut child = run.spawn().unwrap();
        let ok = loop {
            match child.try_wait().unwrap() {
                Some(status) => break status.success(),
                None if start.elapsed() > Duration::from_secs(60) => {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    println!("{name} hangs");
                }
                None => std::thread::sleep(Duration::from_millis(30)),
            }
        };
        println!("{} {name} ({:.1} s)", if ok { "ok    " } else { "FAILED" }, start.elapsed().as_secs_f64());
        if !ok {
            failed.push(*name);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// Plays the three cover services on this computer. It knows covers for "Small Hours", drops the line for "offline", and
/// tells at /log what it was asked.
fn cover_stand_in(books: &std::path::Path) -> String {
    use std::io::{BufRead, BufReader, Write};
    let image = std::fs::read(books.join("Jonah Pike/Harbor Lights/Book 2 - The Lantern Keeper/folder.jpg")).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut asked = Vec::<String>::new();
        for mut stream in server.incoming().flatten() {
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            let path = first.split(' ').nth(1).unwrap_or("").to_string();
            lines.take_while(|l| !l.is_empty()).for_each(drop);
            if path.contains("offline") {
                continue;
            }
            let hit = path.contains("Small+Hours");
            let body = match path.split('/').nth(1).unwrap_or("") {
                "log" => json!(std::mem::take(&mut asked)).to_string().into_bytes(),
                "itunes.apple.com" if hit => json!({"results": [
                    {"collectionName": "Something Else", "artistName": "Nobody", "artworkUrl100": "https://img/x/100x100bb.jpg"},
                    {"collectionName": "Small Hours", "artistName": "Penny Arden", "artworkUrl100": "https://img/good/100x100bb.jpg"},
                ]}).to_string().into_bytes(),
                "img" => image.clone(),
                _ => b"{}".to_vec(),
            };
            if !path.starts_with("/log") {
                asked.push(path);
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(&[head.as_bytes(), &body].concat());
        }
    });
    address
}

/// What the stand-in was asked since the last time.
fn asked() -> Vec<String> {
    use std::io::{Read, Write};
    let server = std::env::var("LECTERN_COVER_SERVER").unwrap();
    let mut s = std::net::TcpStream::connect(server.trim_start_matches("http://")).unwrap();
    s.write_all(b"GET /log HTTP/1.1\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
}

// ---------------------------------------------------------------------- help
fn books() -> PathBuf {
    std::env::var_os("LECTERN_TEST_BOOKS").unwrap().into()
}

fn db() -> Database {
    let dirs = Dirs::from_env();
    dirs.create().unwrap();
    Database::open(&dirs.db()).unwrap()
}

/// Fill the library before the app starts.
fn scanned() -> Database {
    let db = db();
    db.add_folder(books().to_str().unwrap()).unwrap();
    db.set_setting("rewind_on_resume", &json!(false)).unwrap();
    db.set_setting("cover_auto_fetch", &json!(false)).unwrap();
    Scanner::new(Dirs::from_env()).scan(&db, false, &|_, _| {});
    db.set_setting("scan_version", &json!(lectern_core::consts::SCAN_VERSION)).unwrap();
    db
}

fn find(db: &Database, title: &str) -> Book {
    db.all_books().unwrap().into_iter().find(|b| b.title.contains(title)).expect("the book")
}

async fn pause(ms: u64) {
    glib::timeout_future(Duration::from_millis(ms)).await;
}

#[track_caller]
fn until(what: &'static str, f: impl Fn() -> bool) -> impl Future<Output = ()> {
    let at = std::panic::Location::caller();
    async move {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(15), "waited in vain for: {what} ({at})");
            pause(20).await;
        }
    }
}

/// Start the app, do something with it, and quit.
fn with_app<F: Future<Output = ()> + 'static>(
    files: &[PathBuf],
    f: impl FnOnce(Rc<Lectern>, Rc<MainWindow>) -> F + 'static,
) {
    lectern::load_resources();
    let (gtk, state) = application();
    let done = Rc::new(Cell::new(false));
    let (d, g) = (done.clone(), gtk.clone());
    glib::spawn_future_local(async move {
        until("the window", || state.get().is_some_and(|a| a.window().is_some_and(|w| w.window.is_mapped()))).await;
        let app = state.get().unwrap().clone();
        let window = app.window().unwrap();
        until("the first scan", || !app.scanning()).await;
        f(app, window).await;
        d.set(true);
        g.quit();
    });
    let mut args = vec!["lectern".to_string()];
    args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    gtk.run_with_args(&args);
    assert!(done.get(), "the app ended too early");
}

fn near(a: f64, b: f64, by: f64) -> bool {
    (a - b).abs() <= by
}

fn descendants(w: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = vec![w.clone()];
    let mut child = w.first_child();
    while let Some(c) = child {
        out.extend(descendants(&c));
        child = c.next_sibling();
    }
    out
}

fn labels(w: &impl IsA<gtk::Widget>) -> Vec<String> {
    let all = descendants(w.upcast_ref());
    all.iter()
        .filter(|w| w.is_mapped())
        .filter_map(|w| w.downcast_ref::<gtk::Label>())
        .map(|l| l.label().into())
        .collect()
}

// --------------------------------------------------------------------- tests
fn plays_and_keeps_the_place() {
    let id = {
        let db = scanned();
        let b = find(&db, "Quiet Orbit");
        db.save_progress(b.id, 55.0, None, true).unwrap();
        db.set_setting("last_book", &json!(b.id)).unwrap();
        b.id
    };
    with_app(&[], move |app, w| async move {
        assert!(app.player.is_loaded(id) && !app.player.playing());
        assert!(near(app.player.position(), 55.0, 0.01));
        w.open_now_playing();
        w.now_playing.play.emit_clicked();
        until("the sound", || app.player.position() > 56.0).await;
        assert!(app.player.position() < 60.0);
        until("the time to show", || w.now_playing.elapsed.label() != "0:15").await;
        app.player.seek(120.0);
        until("the new place", || app.player.position() > 120.3).await;
        // saved every three seconds while playing
        until("saving by itself", || app.book(id).unwrap().position > 120.0).await;
        app.player.pause();
        let at = app.player.position();
        assert!(near(app.book(id).unwrap().position, at, 0.3));
        app.player.seek(77.0);
        assert!(near(app.book(id).unwrap().position, 77.0, 0.01), "a jump while paused is saved");
        app.player.play();
        pause(700).await;
    });
    // quitting while playing saves too, and the listening time counts
    let saved = db();
    let b = saved.book(id).unwrap().unwrap();
    assert!(b.position > 77.2 && b.position < 80.0, "{}", b.position);
    assert!(saved.listening_total().unwrap() > 3.0);
}

fn goes_on_with_the_next_file() {
    scanned();
    with_app(&[], |app, _| async move {
        let b = find(&app.db, "Lantern Keeper");
        assert_eq!(b.tracks.len(), 4);
        app.set_rate(1.5);
        app.play_book(&b, Some(21.0), true);
        until("the sound", || app.player.position() > 21.3).await;
        let (from, start) = (app.player.position(), Instant::now());
        until("the second file", || app.player.position() > 26.5).await;
        assert!(app.player.position() < 29.0 && app.player.playing());
        // silence between the files would make this longer
        let (time, sound) = (start.elapsed().as_secs_f64(), (app.player.position() - from) / 1.5);
        assert!(near(time, sound, 0.35), "{sound} s of the book took {time} s");
        assert_eq!(app.player.chapter_index(), Some(1));
        app.player.seek(74.0);
        until("the last file", || app.player.position() > 75.5).await;
        app.player.seek(10.0);
        until("the first file again", || near(app.player.position(), 10.8, 0.7)).await;
        assert!(near(app.player.rate(), 1.5, 0.001));
    });
}

fn chapters_and_undo() {
    scanned();
    with_app(&[], |app, w| async move {
        let b = find(&app.db, "Quiet Orbit");
        app.play_book(&b, Some(5.0), false);
        w.show_book(&b);
        pause(600).await;
        let page = w.book_page.borrow().clone().unwrap();
        page.chapter_list.emit_by_name::<()>("row-activated", &[&page.chapter_list.row_at_index(2).unwrap()]);
        until("the third chapter", || near(app.player.position(), 100.5, 0.6)).await;
        assert!(app.player.playing());
        assert_eq!(app.player.chapter_index(), Some(2));
        gtk::prelude::ActionGroupExt::activate_action(&app.gtk, "undo-jump", None);
        until("the place before", || near(app.player.position(), 5.5, 0.6)).await;
        app.player.next_chapter();
        assert_eq!(app.player.chapter_index(), Some(1));
        app.player.previous_chapter();
        assert_eq!(app.player.chapter_index(), Some(0));
        app.player.seek(60.0);
        app.player.previous_chapter();
        assert!(near(app.player.position(), 40.0, 0.4), "to the start of the chapter first");
    });
}

fn speed_and_effects_per_book() {
    scanned();
    with_app(&[], |app, _| async move {
        let (a, b) = (find(&app.db, "Quiet Orbit"), find(&app.db, "Lantern Keeper"));
        app.play_book(&a, Some(10.0), true);
        app.set_rate(2.0);
        let start = Instant::now();
        let from = app.player.position();
        pause(1500).await;
        let speed = (app.player.position() - from) / start.elapsed().as_secs_f64();
        assert!(near(speed, 2.0, 0.35), "{speed}");
        let mut fx = app.effects_for(None).0;
        fx.boost = 1.8;
        fx.eq = [1, 2, 3, -4, 5, 12];
        fx.eq_on = true;
        app.set_effects(&fx, true);
        app.play_book(&b, None, false);
        assert_eq!(app.player.rate(), 2.0, "the last speed is the one for new books");
        app.set_rate(0.8);
        assert_eq!(app.effects_for(app.player.book().as_deref()), (Default::default(), false));
        app.play_book(&a, None, false);
        assert_eq!(app.player.rate(), 2.0);
        assert_eq!(app.effects_for(app.player.book().as_deref()), (fx, true));
        assert_eq!(app.book(b.id).unwrap().rate, Some(0.8));
    });
}

fn keyboard() {
    scanned();
    with_app(&[], |app, w| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(70.0), false);
        let (none, shift) = (gdk::ModifierType::empty(), gdk::ModifierType::SHIFT_MASK);
        let press = |k, m| w.on_key(k, m) == glib::Propagation::Stop;
        assert!(press(gdk::Key::Left, none) && near(app.player.position(), 10.0, 0.01));
        assert!(press(gdk::Key::Right, shift) && near(app.player.position(), 25.0, 0.01));
        assert!(press(gdk::Key::space, none) && app.player.playing());
        assert!(press(gdk::Key::space, none) && !app.player.playing());
        assert!(!press(gdk::Key::Escape, none));
        w.open_now_playing();
        assert!(press(gdk::Key::Escape, none) && !w.now_playing_open());
        // while typing, the keys belong to the text
        w.library.focus_search();
        pause(300).await;
        assert!(!press(gdk::Key::space, none) && !press(gdk::Key::Left, none));
        for (action, keys) in [
            ("app.quit", "<Control>q"),
            ("app.rescan", "F5"),
            ("app.rescan", "<Control>r"),
            ("win.search", "<Control>f"),
            ("app.add-bookmark", "<Control>d"),
            ("app.undo-jump", "<Control>z"),
            ("app.sleep-timer", "<Control>t"),
            ("app.screen-off", "<Control>b"),
            ("app.preferences", "<Control>comma"),
            ("app.shortcuts", "<Control>question"),
        ] {
            assert!(app.gtk.accels_for_action(action).iter().any(|k| k == keys), "{action}");
        }
        for name in ["preferences", "shortcuts", "about", "stats", "sleep-timer"] {
            gtk::prelude::ActionGroupExt::activate_action(&app.gtk, name, None);
            until("a dialog", || w.window.visible_dialog().is_some()).await;
            assert!(!press(gdk::Key::space, none), "keys belong to the dialog");
            w.window.visible_dialog().unwrap().force_close();
            until("no dialog", || w.window.visible_dialog().is_none()).await;
        }
    });
}

fn sleep_timer_ends_with_pause_and_rewind() {
    scanned();
    with_app(&[], |app, _| async move {
        app.set_setting("sleep_rewind_seconds", json!(20));
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(80.0), true);
        until("the sound", || app.player.position() > 80.2).await;
        app.sleep.start_seconds(2);
        let ended = Rc::new(Cell::new(false));
        let e = ended.clone();
        app.events.connect(move |event| e.set(e.get() || matches!(event, Event::SleepExpired)));
        until("the end of the timer", || ended.get()).await;
        assert!(!app.player.playing() && !app.sleep.active());
        assert!(near(app.player.position(), 62.4, 1.0), "{}", app.player.position());
        // the end of the chapter, and back to where the timer started
        app.set_setting("sleep_rewind_whole", json!(true));
        app.player.seek(98.0);
        app.player.play();
        app.sleep.start_end_of_chapter();
        ended.set(false);
        until("the end of the chapter", || ended.get()).await;
        assert!(near(app.player.position(), 98.0, 0.5), "{}", app.player.position());
    });
}

fn pause_ends_the_sleep_timer() {
    scanned();
    with_app(&[], |app, w| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), None, true);
        app.sleep.start_seconds(600);
        assert!(app.sleep.active());
        pause(300).await;
        assert!(labels(&w.library.page).iter().any(|l| l == "10:00" || l == "9:59"));
        app.sleep.extend();
        assert!(near(app.sleep.remaining().unwrap(), 900.0, 2.0));
        app.player.pause();
        assert!(!app.sleep.active());
    });
}

fn bookmarks_in_the_window() {
    scanned();
    with_app(&[], |app, w| async move {
        let b = find(&app.db, "Quiet Orbit");
        app.play_book(&b, Some(70.0), false);
        w.show_book(&b);
        pause(500).await;
        app.add_bookmark();
        let page = w.book_page.borrow().clone().unwrap();
        let list = &page.bookmarks.list;
        assert!(labels(list).iter().any(|l| l == "1:10"), "{:?}", labels(list));
        let id = app.db.bookmarks(b.id).unwrap()[0].id;
        lectern::ui::bookmarks::edit_note(&app, &w.window, id, "");
        until("the note dialog", || w.window.visible_dialog().is_some()).await;
        let dialog = w.window.visible_dialog().unwrap();
        let entry =
            descendants(dialog.upcast_ref()).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
        entry.set_text(" the <storm> ");
        dialog.emit_by_name_with_details::<()>("response", glib::Quark::from_str("save"), &[&"save"]);
        assert_eq!(app.db.bookmarks(b.id).unwrap()[0].note, "the <storm>");
        app.player.seek(5.0);
        list.emit_by_name::<()>("row-activated", &[&list.row_at_index(0).unwrap()]);
        until("the bookmark", || near(app.player.position(), 70.4, 0.5)).await;
        let delete = descendants(list.upcast_ref()).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok());
        delete.last().unwrap().emit_clicked();
        assert!(app.db.bookmarks(b.id).unwrap().is_empty());
        dialog.force_close();
    });
}

fn search_filter_and_views() {
    let db = scanned();
    db.save_progress(find(&db, "Small Hours").id, 30.0, Some(true), false).unwrap();
    with_app(&[], |app, w| async move {
        let l = &w.library;
        let shows = |t: &str| labels(&l.content).iter().any(|x| x == t);
        until("the books", || shows("Small Hours")).await;
        l.search.set_text("lantern PIKE");
        until("the match", || !shows("Small Hours")).await;
        assert!(shows("The Lantern Keeper"));
        l.search.set_text("nothing like this");
        until("no results", || l.stack.visible_child_name().unwrap() == "nomatch").await;
        l.search.set_text("");
        until("everything again", || shows("Small Hours")).await;
        l.filters.set_active_name(Some("finished"));
        assert!(shows("Small Hours") && !shows("The Lantern Keeper"));
        l.filters.set_active_name(Some("all"));
        l.view_toggle.set_active_name(Some("list"));
        let group = l.page.clone().upcast::<gtk::Widget>();
        group.activate_action("library.group", Some(&"author".to_variant())).unwrap();
        group.activate_action("library.sort", Some(&"title".to_variant())).unwrap();
        pause(300).await;
        assert!(shows("Penny Arden") && shows("Ines Calloway"));
        assert_eq!(["view", "group", "sort", "filter"].map(|k| app.text(k)), ["list", "author", "title", "all"]);
    });
}

fn book_page_and_menu_actions() {
    scanned();
    with_app(&[], |app, w| async move {
        let b = find(&app.db, "Lantern Keeper");
        w.show_book(&b);
        pause(500).await;
        let page = w.book_page.borrow().clone().unwrap();
        assert_eq!(page.play.label().unwrap(), "Play");
        let texts = labels(&page.page);
        for t in ["The Lantern Keeper", "Jonah Pike", "Harbor Lights · Book 2", "1 min · 4 chapters · 4 files"] {
            assert!(texts.iter().any(|l| l == t), "{t} in {texts:?}");
        }
        let run = |name: &str| {
            let (_, id) = gio::Action::parse_detailed_name(&lectern::ui::window::book_action(name, b.id)).unwrap();
            let action = w.window.lookup_action(name).unwrap();
            assert_eq!(
                action.parameter_type().as_deref(),
                id.as_ref().map(|v| v.type_()),
                "GTK greys it out otherwise"
            );
            action.activate(id.as_ref());
        };
        run("toggle-finished");
        assert!(app.book(b.id).unwrap().finished);
        assert_eq!(page.play.label().unwrap(), "Listen Again");
        run("toggle-finished");
        assert!(!app.book(b.id).unwrap().finished);
        run("play-book");
        until("the sound", || app.player.position() > 0.5).await;
        assert_eq!(page.play.label().unwrap(), "Pause");
        run("reset-progress");
        assert!(!app.player.playing() && app.player.position() < 0.1);
        page.play.emit_clicked();
        assert!(app.player.playing());
        // a closed page lets go of everything
        let weak = Rc::downgrade(&page);
        drop(page);
        w.nav.pop();
        until("the page to be freed", || weak.upgrade().is_none()).await;
    });
}

fn media_keys() {
    scanned();
    with_app(&[], |app, _| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(50.0), false);
        let name = format!("org.mpris.MediaPlayer2.lectern.test{}", std::process::id());
        let proxy = |iface: &'static str| {
            let name = name.clone();
            async move {
                let flags = gio::DBusProxyFlags::NONE;
                let path = "/org/mpris/MediaPlayer2";
                gio::DBusProxy::for_bus_future(gio::BusType::Session, flags, None, &name, path, iface).await.unwrap()
            }
        };
        let player = proxy("org.mpris.MediaPlayer2.Player").await;
        let props = proxy("org.freedesktop.DBus.Properties").await;
        let get = |p: &'static str| {
            let props = props.clone();
            async move {
                let args = ("org.mpris.MediaPlayer2.Player", p).to_variant();
                let v = props.call_future("Get", Some(&args), gio::DBusCallFlags::NONE, 2000).await.unwrap();
                v.child_value(0).as_variant().unwrap()
            }
        };
        let call = |m: &'static str, args: Option<glib::Variant>| {
            let player = player.clone();
            async move { player.call_future(m, args.as_ref(), gio::DBusCallFlags::NONE, 2000).await.unwrap() }
        };
        let signals = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let s = signals.clone();
        player.connect_local("g-signal", false, move |a| {
            s.borrow_mut().push(a[2].get::<String>().unwrap());
            None
        });
        let s = signals.clone();
        player.connect_local("g-properties-changed", false, move |a| {
            let v = a[1].get::<glib::Variant>().unwrap();
            s.borrow_mut().extend(v.iter().map(|e| e.child_value(0).str().unwrap().to_string()));
            None
        });
        assert_eq!(get("PlaybackStatus").await.str(), Some("Paused"));
        call("PlayPause", None).await;
        assert_eq!(get("PlaybackStatus").await.str(), Some("Playing"));
        call("Pause", None).await;
        assert!(near(get("Position").await.get::<i64>().unwrap() as f64 / 1e6, 10.2, 0.4), "within the chapter");
        call("Next", None).await;
        assert_eq!(app.player.chapter_index(), Some(2));
        call("Previous", None).await;
        assert_eq!(app.player.chapter_index(), Some(1));
        call("Seek", Some((5_000_000i64,).to_variant())).await;
        assert!(near(app.player.position(), 45.0, 0.1));
        let data = glib::VariantDict::new(Some(&get("Metadata").await));
        assert_eq!(data.lookup::<String>("xesam:title").unwrap().unwrap(), "Chapter One: Drift");
        assert_eq!(data.lookup::<i64>("mpris:length").unwrap(), Some(60_000_000));
        assert_eq!(data.lookup::<Vec<String>>("xesam:artist").unwrap().unwrap(), ["Mara Ellison"]);
        let track = data.lookup_value("mpris:trackid", None).unwrap();
        call("SetPosition", Some(glib::Variant::tuple_from_iter([track, 20_000_000i64.to_variant()]))).await;
        assert!(near(app.player.position(), 60.0, 0.1));
        let rate = ("org.mpris.MediaPlayer2.Player", "Rate", 1.5f64.to_variant()).to_variant();
        props.call_future("Set", Some(&rate), gio::DBusCallFlags::NONE, 2000).await.unwrap();
        assert_eq!(app.player.rate(), 1.5);
        pause(200).await;
        for s in ["Seeked", "PlaybackStatus", "Metadata", "Rate"] {
            assert!(signals.borrow().iter().any(|x| x == s), "{s} in {:?}", signals.borrow());
        }
    });
}

fn closed_window_goes_on_playing() {
    scanned();
    with_app(&[], |app, w| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(10.0), true);
        w.window.close();
        pause(800).await;
        assert!(!w.window.is_visible() && app.player.playing() && app.player.position() > 10.4);
        assert!(app.flag("background_hint_shown"));
        app.gtk.activate();
        until("the window again", || w.window.is_mapped()).await;
        let size = app.setting("window_size");
        assert!(size[0].as_i64() > Some(359) && size[1].as_i64() > Some(339), "{size}");
    });
}

fn new_book_appears_by_itself() {
    scanned();
    with_app(&[], |app, w| async move {
        let n = app.books().len();
        let from = books().join("Penny Arden - Small Hours.flac");
        std::fs::create_dir(books().join("New")).unwrap();
        pause(300).await;
        std::fs::copy(from, books().join("New/Rosa Lind - Tide Tables.flac")).unwrap();
        until("the new book", || app.books().len() == n + 1).await;
        until("its tile", || labels(&w.library.content).iter().any(|l| l == "Rosa Lind")).await;
    });
}

fn moved_book_is_followed() {
    scanned();
    with_app(&[], |app, _| async move {
        let b = find(&app.db, "Small Hours");
        app.play_book(&b, Some(12.0), true);
        until("the sound", || app.player.position() > 12.3).await;
        app.player.pause();
        std::fs::rename(&b.path, books().join("Moved.flac")).unwrap();
        until("the new place", || app.player.book().is_some_and(|b| b.path.ends_with("Moved.flac"))).await;
        let now = app.book(b.id).unwrap();
        assert!(now.path.ends_with("Moved.flac") && near(now.position, 12.5, 0.6));
    });
}

fn file_from_outside() {
    scanned();
    let folder = books().parent().unwrap().join("Downloads");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("Kit Moss - Far Shore.mp3");
    std::fs::copy(books().join("Jonah Pike/Harbor Lights/Book 2 - The Lantern Keeper/Part 1.mp3"), &file).unwrap();
    with_app(&[file], |app, w| async move {
        until("the book", || app.player.book().is_some_and(|b| b.title == "Far Shore")).await;
        assert!(app.player.playing() && w.now_playing_open());
        assert_eq!(app.player.book().unwrap().author, "Kit Moss");
    });
}

fn missing_file_can_be_played_later() {
    let db = scanned();
    let b = find(&db, "Small Hours");
    db.save_progress(b.id, 14.0, None, true).unwrap();
    db.set_setting("last_book", &json!(b.id)).unwrap();
    db.set_setting("scan_version", &json!(lectern_core::consts::SCAN_VERSION)).unwrap();
    // on a drive that comes later: the folder isn't there
    let away = books().with_extension("away");
    std::fs::rename(books(), &away).unwrap();
    with_app(&[], move |app, _| async move {
        assert!(app.player.is_loaded(b.id));
        app.player.play();
        until("the error", || !app.player.playing()).await;
        assert!(near(app.player.position(), 14.0, 0.01), "the place stays");
        std::fs::rename(&away, books()).unwrap();
        app.player.play();
        until("the sound", || app.player.position() > 14.3).await;
        assert!(app.player.position() < 17.0);
    });
}

fn unreadable_library_is_reported_and_left_alone() {
    let dirs = Dirs::from_env();
    dirs.create().unwrap();
    let junk = b"not a database, but maybe something that can still be repaired. ".repeat(50);
    std::fs::write(dirs.db(), &junk).unwrap();
    lectern::load_resources();
    let (gtk, state) = application();
    let g = gtk.clone();
    glib::spawn_future_local(async move {
        until("the message", || g.active_window().is_some_and(|w| w.is_mapped())).await;
        let texts = labels(&g.active_window().unwrap());
        assert!(texts.iter().any(|t| t.contains("Lectern Can't Start")), "{texts:?}");
        assert!(state.get().is_none());
        g.quit();
    });
    gtk.run_with_args(&["lectern"]);
    assert_eq!(std::fs::read(dirs.db()).unwrap(), junk);
}

fn signal_saves_the_place() {
    let id = find(&scanned(), "Quiet Orbit").id;
    lectern::load_resources();
    let (gtk, state) = application();
    glib::spawn_future_local(async move {
        until("the window", || state.get().is_some_and(|a| a.window().is_some_and(|w| w.window.is_mapped()))).await;
        let app = state.get().unwrap();
        app.play_book(&app.book(id).unwrap(), Some(33.0), true);
        until("the sound", || app.player.position() > 33.4).await;
        std::process::Command::new("kill").arg(std::process::id().to_string()).status().unwrap();
    });
    gtk.run_with_args(&["lectern"]);
    let b = db().book(id).unwrap().unwrap();
    assert!(near(b.position, 33.7, 0.8), "{}", b.position);
}

fn finished_book() {
    scanned();
    with_app(&[], |app, _| async move {
        let b = find(&app.db, "Small Hours");
        app.play_book(&b, Some(28.5), true);
        until("the end", || app.book(b.id).unwrap().finished).await;
        assert!(!app.player.playing() && near(app.player.position(), 30.0, 0.1));
        app.player.play();
        until("the start again", || app.player.position() > 0.2).await;
        assert!(app.player.position() < 5.0);
    });
}

fn nothing_is_drawn_when_nothing_changes() {
    scanned();
    with_app(&[], |app, w| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(41.0), false);
        pause(4000).await;
        let drawn = Rc::new(Cell::new(0));
        let d = drawn.clone();
        w.window.frame_clock().unwrap().connect_paint(move |_| d.set(d.get() + 1));
        pause(3000).await;
        assert_eq!(drawn.get(), 0, "pictures drawn while idle");
        app.player.play();
        pause(1500).await;
        drawn.set(0);
        pause(4000).await;
        // the bar at the bottom moves by a pixel now and then
        assert!(drawn.get() <= 40, "{} pictures in 4 s in the library", drawn.get());
        w.window.set_visible(false);
        pause(300).await;
        drawn.set(0);
        pause(2000).await;
        assert_eq!(drawn.get(), 0, "pictures drawn while hidden");
        app.player.pause();
    });
}

fn fits_narrow_and_low_windows() {
    let id = find(&scanned(), "Quiet Orbit").id;
    db().set_setting("window_size", &json!([380, 640])).unwrap();
    with_app(&[], move |app, w| async move {
        app.play_book(&app.book(id).unwrap(), Some(50.0), false);
        pause(600).await;
        assert!(!w.library.view_toggle.is_visible(), "as narrow as a phone");
        w.open_now_playing();
        pause(800).await;
        let inside = |b: &gtk::Widget| {
            let r = b.compute_bounds(&w.window).unwrap();
            r.x() >= 0.0
                && r.x() + r.width() <= w.window.width() as f32
                && r.y() + r.height() <= w.window.height() as f32
        };
        assert!(inside(w.now_playing.play.upcast_ref()));
        w.window.set_default_size(900, 420);
        until("the low layout", || w.window.height() < 450).await;
        pause(600).await;
        let cover = w.now_playing.cover.compute_bounds(&w.window).unwrap();
        let play = w.now_playing.play.compute_bounds(&w.window).unwrap();
        assert!(cover.x() + cover.width() < play.x(), "the cover is beside the controls");
        assert!(inside(w.now_playing.play.upcast_ref()));
    });
}

fn buttons(w: &impl IsA<gtk::Widget>, text: &str) -> gtk::Button {
    let all = descendants(w.upcast_ref()).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok());
    all.into_iter().find(|b| b.label().is_some_and(|l| l == text)).expect("the button")
}

fn details_and_cover() {
    let db = scanned();
    let b = find(&db, "Small Hours");
    let keep = serde_json::Map::from_iter([("of a later version".to_string(), json!([1, 2.5]))]);
    db.set_overrides(b.id, &keep).unwrap();
    with_app(&[], move |app, w| async move {
        app.play_book(&b, None, false);
        lectern::ui::dialogs::edit_details(&app, &app.book(b.id).unwrap()).present(Some(&w.window));
        until("the dialog", || w.window.visible_dialog().is_some()).await;
        let dialog = w.window.visible_dialog().unwrap();
        let rows = descendants(dialog.upcast_ref()).into_iter().filter_map(|w| w.downcast::<adw::EntryRow>().ok());
        let rows: Vec<_> = rows.collect();
        assert_eq!(rows[0].text(), "Small Hours");
        rows[0].set_text("  Smaller Hours ");
        rows[3].set_text("Nights");
        buttons(&dialog, "Save").emit_clicked();
        let now = app.book(b.id).unwrap();
        assert_eq!(
            (now.title.as_str(), now.series.as_str(), now.author.as_str()),
            ("Smaller Hours", "Nights", "Penny Arden")
        );
        assert_eq!(now.overrides["of a later version"], json!([1, 2.5]));
        assert_eq!(now.overrides.len(), 3, "only what was changed is stored");
        assert_eq!(app.player.book().unwrap().title, "Smaller Hours");
        app.scan(true);
        until("the scan", || !app.scanning()).await;
        assert_eq!(app.book(b.id).unwrap().title, "Smaller Hours");

        let image = books().join("Jonah Pike/Harbor Lights/Book 2 - The Lantern Keeper/folder.jpg");
        app.choose_cover(&b, &image);
        let path = app.book(b.id).unwrap().cover_path.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&image).unwrap());
        assert_eq!(app.db.cover_source(b.id).unwrap().as_deref(), Some("user"));
        w.open_now_playing();
        until("the picture", || w.now_playing.cover.has_picture()).await;
        app.scan(true);
        until("the scan", || !app.scanning()).await;
        assert_eq!(app.book(b.id).unwrap().cover_path, Some(path));
    });
}

fn missing_covers_are_fetched() {
    let db = scanned();
    db.set_setting("cover_auto_fetch", &json!(true)).unwrap();
    let without: Vec<Book> = db.all_books().unwrap().into_iter().filter(|b| b.cover_path.is_none()).collect();
    assert!(without.len() > 1 && without.iter().any(|b| b.title == "Small Hours"), "{without:?}");
    let id = find(&db, "Small Hours").id;
    with_app(&[], move |app, w| async move {
        app.play_book(&app.book(id).unwrap(), None, false);
        until("the cover", || app.db.cover_source(id).unwrap().as_deref() == Some("online")).await;
        w.open_now_playing();
        until("the picture", || w.now_playing.cover.has_picture()).await;
        let missed = || app.setting("cover_misses").as_object().map_or(0, |m| m.len());
        until("the others", || missed() == without.len() - 1).await;
        let questions = asked();
        let about = |t: &str| questions.iter().filter(|q| q.contains(t)).count();
        assert_eq!((about("Small+Hours"), about("Quiet+Orbit")), (1, 0), "{questions:?}");
        assert!(questions.iter().any(|q| q.contains("/img/good/3000x3000bb.jpg")));
        app.scan(false);
        until("the scan", || !app.scanning()).await;
        pause(800).await;
        assert_eq!(asked(), Vec::<String>::new(), "not again before a week is over");
    });
}

fn find_cover_and_embed_it() {
    let db = scanned();
    let b = find(&db, "Small Hours");
    db.set_setting("cover_embed", &json!(true)).unwrap();
    with_app(&[], move |app, w| async move {
        assert_eq!(asked(), Vec::<String>::new(), "switched off, nothing is asked");
        let picker = lectern::ui::coverpicker::CoverPicker::new(&app, &b);
        picker.dialog.present(Some(&w.window));
        let shows = |p: &'static str| picker.stack.visible_child_name().is_some_and(|n| n == p);
        until("results", || shows("results")).await;
        let texts = labels(&picker.dialog);
        assert!(texts.iter().any(|t| t == "iTunes · 100% match"), "{texts:?}");
        for (query, page) in [("offline", "offline"), ("unknown", "empty"), ("Small Hours Penny Arden", "results")] {
            picker.entry.set_text(query);
            picker.search();
            until(page, || shows(page)).await;
        }
        assert!(picker.apply.is_sensitive());
        picker.apply.emit_clicked();
        until("the question", || w.window.visible_dialog().is_some_and(|d| d.is::<adw::AlertDialog>())).await;
        let now = app.book(b.id).unwrap();
        assert_eq!(app.db.cover_source(b.id).unwrap().as_deref(), Some("online"));
        let before = std::fs::read(&b.path).unwrap();
        assert!(lectern_core::tags::read(&b.path).unwrap().cover.is_none());
        let ask = w.window.visible_dialog().unwrap();
        ask.emit_by_name_with_details::<()>("response", glib::Quark::from_str("embed"), &[&"embed"]);
        ask.force_close();
        until("the file", || lectern_core::tags::read(&b.path).unwrap().cover.is_some()).await;
        let (data, _) = lectern_core::tags::read(&b.path).unwrap().cover.unwrap();
        assert_eq!(data, std::fs::read(now.cover_path.unwrap()).unwrap());
        let after = std::fs::read(&b.path).unwrap();
        assert!(after.ends_with(&before[before.len() - 5000..]));
    });
}

fn details_into_the_files() {
    let db = scanned();
    let b = find(&db, "Lantern Keeper");
    with_app(&[], move |app, w| async move {
        app.play_book(&b, Some(2.0), true);
        lectern::ui::dialogs::edit_details(&app, &b).present(Some(&w.window));
        until("the dialog", || w.window.visible_dialog().is_some()).await;
        let dialog = w.window.visible_dialog().unwrap();
        let all = descendants(dialog.upcast_ref());
        all.iter().filter_map(|w| w.downcast_ref::<adw::EntryRow>()).nth(2).unwrap().set_text("Sam Reed");
        all.iter().filter_map(|w| w.downcast_ref::<adw::SwitchRow>()).next().unwrap().set_active(true);
        let read = |i: usize| lectern_core::tags::read(&b.tracks[i].path).unwrap();
        let old = read(1);
        assert_ne!(old.tags.get("narrator").map(String::as_str), Some("Sam Reed"));
        buttons(&dialog, "Save").emit_clicked();
        until("the question", || w.window.visible_dialog().is_some_and(|d| d.is::<adw::AlertDialog>())).await;
        let ask = w.window.visible_dialog().unwrap();
        assert!(ask.downcast_ref::<adw::AlertDialog>().unwrap().body().contains("4 audio files"));
        pause(300).await;
        assert_eq!(read(1).tags, old.tags, "nothing without a yes");
        ask.emit_by_name_with_details::<()>("response", glib::Quark::from_str("write"), &[&"write"]);
        until("the last file", || read(3).tags.get("narrator").is_some_and(|n| n == "Sam Reed")).await;
        let new = read(1);
        assert_eq!(
            (new.duration, new.tags.get("title")),
            (old.duration, old.tags.get("title")),
            "titles are chapters"
        );
        assert_eq!(app.book(b.id).unwrap().narrator, "Sam Reed");
        // the book plays on, also into files written in the meantime
        app.player.seek(24.0);
        until("the second file", || app.player.position() > 26.0).await;
        assert!(app.player.playing());
        until("the scan", || !app.scanning()).await;
        assert!(near(app.book(b.id).unwrap().duration, b.duration, 0.0001));
        ask.force_close();
    });
}

fn settings_from_the_dialogs() {
    scanned();
    with_app(&[], |app, w| async move {
        assert!(!w.mini.root.is_mapped());
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(60.0), true);
        until("the small player", || w.mini.root.is_mapped()).await;
        w.show_sleep_timer();
        until("the dialog", || w.window.visible_dialog().is_some()).await;
        buttons(&w.window.visible_dialog().unwrap(), "15 min").emit_clicked();
        assert!(near(app.sleep.remaining().unwrap(), 900.0, 1.0));
        assert_eq!(app.setting("sleep_last"), json!({"mode": "duration", "seconds": 900, "minutes": 15}));
        until("no dialog", || w.window.visible_dialog().is_none()).await;
        w.show_preferences();
        until("the dialog", || w.window.visible_dialog().is_some()).await;
        let dialog = w.window.visible_dialog().unwrap();
        let all = descendants(dialog.upcast_ref());
        let spin = |t: &str| {
            let mut rows = all.iter().filter_map(|w| w.downcast_ref::<adw::SpinRow>());
            rows.find(|r| r.title() == t).unwrap().clone()
        };
        spin("Skip Back").set_value(45.0);
        assert_eq!(app.setting("skip_back"), json!(45));
        assert!(labels(&w.mini.root).iter().any(|l| l == "45"), "{:?}", labels(&w.mini.root));
        let mut switches = all.iter().filter_map(|w| w.downcast_ref::<adw::SwitchRow>());
        switches.find(|r| r.title() == "Fade Out").unwrap().set_active(false);
        assert_eq!((app.setting("sleep_fade"), app.sleep_fade()), (json!(false), 0.0));
        let theme = all.iter().find_map(|w| w.downcast_ref::<adw::ComboRow>()).unwrap();
        theme.set_selected(3);
        assert_eq!(app.text("theme"), "paper");
        assert!(!adw::StyleManager::default().is_dark());
        theme.set_selected(1);
        assert!(adw::StyleManager::default().is_dark());
        app.player.pause();
    });
    // stored as the Python version stores them
    let db = db();
    assert_eq!((db.setting("skip_back"), db.setting("theme")), (json!(45), json!("lectern")));
}

fn goes_back_after_a_long_break() {
    let db = scanned();
    let b = find(&db, "Quiet Orbit");
    db.save_progress(b.id, 60.0, None, true).unwrap();
    db.set_setting("last_book", &json!(b.id)).unwrap();
    db.set_setting("rewind_on_resume", &json!(true)).unwrap();
    db.set_setting("rewind_after_minutes", &json!(0.01)).unwrap();
    with_app(&[], |app, _| async move {
        pause(800).await;
        app.player.play();
        until("the sound", || app.player.position() > 50.2).await;
        assert!(app.player.position() < 53.0);
    });
}
