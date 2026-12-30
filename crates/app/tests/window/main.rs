//! Uses the real window. Does nothing under plain `cargo test`: tests/rust/run_window_tests.sh starts it on a private
//! display, with its own D-Bus and folders and without sound.
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use lectern::app::{Lectern, application, application_called};
use lectern::events::Event;
use lectern::ui::cover::CoverImage;
use lectern::ui::window::MainWindow;
use lectern_core::consts::Dirs;
use lectern_core::db::Database;
use lectern_core::models::Book;
use lectern_core::scanner::Scanner;
use serde_json::{Value, json};
use std::cell::Cell;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

mod controls;
mod desktop;
mod surroundings;

use controls::*;
use surroundings::*;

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
    continue_card_plays_and_pauses,
    media_keys,
    closed_window_goes_on_playing,
    new_book_appears_by_itself,
    moved_book_is_followed,
    another_book_over_the_loaded_one,
    replaced_cover_shows_everywhere,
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
    plays_on_a_chromecast,
    chromecast_goes_through_the_files,
    plays_on_a_roku,
    plays_on_a_limited_roku,
    plays_on_dlna,
    plays_over_airplay,
    device_that_cannot_reach_us,
    screen_off_on_hyprland,
    screen_off_on_hyprland_with_lua,
    screen_off_on_gnome,
    screen_off_on_plasma,
    no_suspend_while_playing,
    opens_the_folder,
    second_start_and_command_line,
    without_a_display,
    maximized_is_kept,
    speed_and_skip_silence_button,
    effects_button,
    menu_on_a_tile,
    loaded_book_follows_its_files,
    progress_of_a_scan,
    reads_again_after_new_rules,
    icons_are_found,
    icons_are_found_in_the_preview,
);

fn main() {
    let Some(books) = std::env::var_os("LECTERN_TEST_BOOKS").map(PathBuf::from) else { return };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, name] = &args[..]
        && flag == "--run"
    {
        if std::env::var("LECTERN_DEBUG").is_ok_and(|d| !d.is_empty()) {
            lectern::logging::set_up(&Dirs::from_env().state);
        }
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
        surroundings_for(name, home.path(), &mut run);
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

/// Some tests want another desktop around them.
fn surroundings_for(test: &str, home: &std::path::Path, run: &mut std::process::Command) {
    if test.contains("hyprland") {
        // notes what it is told; the screen is dark until there is a file called "on"
        let folder = home.join("hyprctl");
        std::fs::create_dir(&folder).unwrap();
        let answer = if test.ends_with("lua") { "ok" } else { "error" };
        let script = format!(
            "#!/bin/sh\ncd {}\necho \"$*\" >>log\ncase \"$*\" in\n*monitors) [ -e on ] && s=true || s=false\n\
             echo '[{{\"dpmsStatus\": '$s'}}]';;\n*getoption*) echo '{{\"int\": 0}}';;\neval*) echo {answer};;\nesac\n",
            folder.display()
        );
        std::fs::write(folder.join("hyprctl"), script).unwrap();
        let made = std::process::Command::new("chmod").arg("+x").arg(folder.join("hyprctl")).status().unwrap();
        assert!(made.success());
        let path = format!("{}:{}", folder.display(), std::env::var("PATH").unwrap());
        run.env("PATH", path).env("HYPRLAND_INSTANCE_SIGNATURE", "test").env("LECTERN_TEST_HYPRCTL", &folder);
    }
    for (what, desktop) in [("gnome", "GNOME"), ("plasma", "KDE")] {
        if test.contains(what) {
            run.env("XDG_CURRENT_DESKTOP", desktop);
        }
    }
    if test == "maximized_is_kept" {
        run.env("GDK_BACKEND", "broadway");
    }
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
    with_app_called("io.github.dork40.Lectern", files, f);
}

fn with_app_called<F: Future<Output = ()> + 'static>(
    id: &str,
    files: &[PathBuf],
    f: impl FnOnce(Rc<Lectern>, Rc<MainWindow>) -> F + 'static,
) {
    lectern::load_resources();
    let (gtk, state) = application_called(id);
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

fn continue_card_plays_and_pauses() {
    {
        let db = scanned();
        let b = find(&db, "Quiet Orbit");
        db.save_progress(b.id, 55.0, None, true).unwrap();
    }
    with_app(&[], |app, w| async move {
        let button = |w: &MainWindow| {
            let all = descendants(w.window.upcast_ref());
            all.into_iter().find(|c| c.has_css_class("hero-play")).and_downcast::<gtk::Button>().expect("the button")
        };
        let shows = |w: &MainWindow, icon: &str, tip: &str| {
            let b = button(w);
            b.icon_name().is_some_and(|i| i == icon) && b.tooltip_text().is_some_and(|t| t == tip)
        };
        assert!(shows(&w, "media-playback-start-symbolic", "Resume"));
        button(&w).emit_clicked();
        until("the sound", || app.player.position() > 55.5).await;
        until("the button to say pause", || shows(&w, "media-playback-pause-symbolic", "Pause")).await;
        button(&w).emit_clicked();
        assert!(!app.player.playing(), "the pause button pauses");
        until("the button to say play", || shows(&w, "media-playback-start-symbolic", "Resume")).await;
        let at = app.player.position();
        button(&w).emit_clicked();
        until("the sound again", || app.player.playing() && app.player.position() > at + 0.3).await;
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

/// The place of the old one must not go to the new one.
fn another_book_over_the_loaded_one() {
    scanned();
    with_app(&[], |app, _| async move {
        let old = find(&app.db, "Small Hours");
        app.play_book(&old, Some(12.0), true);
        until("the sound", || app.player.position() > 12.3).await;
        app.add_bookmark();
        app.player.pause();
        let new = books().join("new.flac.part");
        let mut c = std::process::Command::new("ffmpeg");
        c.args(["-loglevel", "error", "-f", "lavfi", "-i", "sine=duration=50", "-metadata", "title=Paper Boats"]);
        let made = c.args(["-metadata", "artist=Ada Finch", "-f", "flac"]).arg(&new).status().unwrap();
        assert!(made.success());
        std::fs::rename(&new, &old.path).unwrap();
        until("the new book", || app.books().iter().any(|b| b.title == "Paper Boats")).await;
        until("the scan", || !app.scanning()).await;
        let now = find(&app.db, "Paper Boats");
        assert!(now.id != old.id && now.path == old.path && now.position == 0.0);
        assert!(app.db.bookmarks(now.id).unwrap().is_empty() && app.book(old.id).is_none());
        assert!(app.player.book().is_none());
        assert_eq!(app.db.bookmarks(old.id).unwrap().len(), 1, "kept out of sight");
        app.play_book(&now, None, true);
        until("the sound", || app.player.position() > 0.2).await;
    });
}

/// Every icon named in the source, Lectern's own from inside the program.
fn icons(id: &str) {
    fn names(folder: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
        for e in std::fs::read_dir(folder).unwrap().flatten() {
            if e.path().is_dir() {
                names(&e.path(), out);
            } else {
                let text = std::fs::read_to_string(e.path()).unwrap();
                out.extend(
                    text.split('"').filter(|t| t.ends_with("-symbolic") && !t.contains(' ')).map(str::to_string),
                );
            }
        }
    }
    let mut all = Default::default();
    names(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    let inside = format!("{}/icons/scalable/actions", lectern::RESOURCES);
    let own = |n: &String| n.starts_with("lectern-");
    assert!(all.iter().filter(|n| own(n)).count() > 15 && all.contains("lectern-sort-symbolic"), "{all:?}");
    scanned();
    with_app_called(id, &[], move |_, w| async move {
        let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&w.window));
        for file in gio::resources_enumerate_children(&inside, gio::ResourceLookupFlags::NONE).unwrap() {
            all.insert(file.trim_end_matches(".svg").to_string());
        }
        for name in &all {
            assert!(theme.has_icon(name), "{name} is not found");
            let flags = gtk::IconLookupFlags::empty();
            let icon = theme.lookup_icon(name, &[], 16, 1, gtk::TextDirection::Ltr, flags);
            let from = icon.file().map(|f| f.uri().to_string()).unwrap_or_default();
            assert!(!own(name) || from.contains(&inside), "{name} comes from {from}");
        }
    });
}

fn icons_are_found() {
    icons("io.github.dork40.Lectern");
}

fn icons_are_found_in_the_preview() {
    icons("io.github.dork40.Lectern.Preview");
}

fn paint(path: &std::path::Path, color: u32) {
    let image = gdk::gdk_pixbuf::Pixbuf::new(gdk::gdk_pixbuf::Colorspace::Rgb, false, 8, 400, 400).unwrap();
    image.fill(color);
    image.savev(path, "jpeg", &[]).unwrap();
}

/// All covers of this book that are on display show mostly blue.
fn blue(root: &impl IsA<gtk::Widget>) -> bool {
    let all = descendants(root.upcast_ref()).into_iter().filter_map(|w| w.downcast::<CoverImage>().ok());
    let pictures: Vec<_> = all.filter_map(|c| c.picture()).collect();
    let one = |t: &gdk::Texture| {
        let mut data = vec![0; t.width() as usize * t.height() as usize * 4];
        t.download(&mut data, t.width() as usize * 4); // blue, green, red
        data[0] > 200 && data[2] < 60
    };
    pictures.iter().any(one)
}

fn replaced_cover_shows_everywhere() {
    let db = scanned();
    let b = find(&db, "Lantern Keeper");
    with_app(&[], move |app, w| async move {
        app.play_book(&b, None, false);
        w.show_book(&b);
        w.open_now_playing();
        until("the picture", || w.now_playing.cover.has_picture()).await;
        let page = w.book_page.borrow().clone().unwrap();
        assert!(!blue(&w.library.content) && !blue(&page.page) && !blue(&w.now_playing.root));
        let told = Rc::new(Cell::new(0));
        let t = told.clone();
        app.events.connect(move |e| t.set(t.get() + u32::from(matches!(e, Event::Book))));
        app.scan(false);
        until("the scan", || !app.scanning()).await;
        pause(300).await;
        assert_eq!(told.get(), 0, "the same picture is not told again");
        let image = b.cover_path.clone().unwrap();
        paint(image.as_ref(), 0x1010_f0ff);
        app.scan(false);
        until("the new picture in Now Playing", || blue(&w.now_playing.root)).await;
        until("the new picture on the book's page", || blue(&page.page)).await;
        until("the new picture in the library", || blue(&w.library.content)).await;
        assert!(told.get() > 0, "the desktop's player display and devices are told");
        until("its colour", || lectern::ui::cover::color_of(&image).is_some_and(|c| c.2 > c.0)).await;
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
        until("the dialog", || picker.dialog.is_mapped() && !labels(&picker.dialog).is_empty()).await;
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

// ------------------------------------------------------------ other devices
/// What the stand-ins from fake_devices.py noted since the last time.
fn devices(path: &str) -> Vec<Value> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect("10.77.0.1:9999").unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// Something of this kind that a device noted. The log is emptied by `devices("/log")` only.
fn noted(device: &str, what: &str) -> Option<Value> {
    devices("/").into_iter().rfind(|e| e["device"] == device && e["what"] == what)
}

/// Open the menu, wait for the devices and choose one.
async fn play_on(app: &Rc<Lectern>, w: &Rc<MainWindow>, name: &'static str) {
    w.open_now_playing();
    until("the page", || w.now_playing.root.is_mapped()).await;
    let all = descendants(w.now_playing.root.upcast_ref());
    let mut buttons = all.iter().filter_map(|w| w.downcast_ref::<gtk::MenuButton>());
    let button = buttons.find(|b| b.tooltip_text().is_some_and(|t| t == "Play On…")).unwrap();
    button.popup();
    let popover = button.popover().unwrap();
    until("the search", || app.cast.scanning()).await;
    assert!(labels(&popover).iter().any(|l| l == "Looking for TVs and speakers…"));
    until("the devices", || !app.cast.scanning()).await;
    let list = descendants(popover.upcast_ref()).into_iter().find_map(|w| w.downcast::<gtk::ListBox>().ok()).unwrap();
    let title = |i| list.row_at_index(i).map(|r| r.downcast::<adw::ActionRow>().unwrap().title().to_string());
    let titles: Vec<String> = (0..).map_while(title).collect();
    // the Roku speaks no AirPlay here, so it is there as a Roku
    let expected = ["This Computer", "Bedroom TV", "Den &amp; Roku", "Kitchen &lt;Speaker&gt;", "Living Room"];
    assert_eq!(titles, expected);
    let row = list.row_at_index(titles.iter().position(|t| t == name).unwrap() as i32).unwrap();
    list.emit_by_name::<()>("row-activated", &[&row]);
}

fn shows(w: &impl IsA<gtk::Widget>, text: &str) -> bool {
    labels(w).iter().any(|l| l == text)
}

fn plays_on_a_chromecast() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/log");
        let b = find(&app.db, "Quiet Orbit");
        app.play_book(&b, Some(50.0), true);
        until("the sound", || app.player.position() > 50.3).await;
        play_on(&app, &w, "Living Room").await;
        until("the device", || app.player.cast_name().is_some_and(|n| n == "Living Room")).await;
        until("the file", || noted("chromecast", "fetched").is_some()).await;
        let (load, file) = (noted("chromecast", "LOAD").unwrap(), noted("chromecast", "fetched").unwrap());
        let start = load["currentTime"].as_f64().unwrap();
        assert!(start > 50.3 && start < 70.0 && load["autoplay"] == true, "{load}");
        assert_eq!(
            (&load["metadata"]["albumName"], &load["metadata"]["artist"]),
            (&json!("The Quiet Orbit"), &json!("Mara Ellison"))
        );
        assert_eq!(
            (&file["path"], &file["status"], &file["type"]),
            (&json!("media"), &json!(206), &json!("audio/mp4"))
        );
        assert_eq!(file["audio"], true);
        assert!(shows(&w.now_playing.root, "Playing on Living Room"));
        until("the place there", || app.player.position() > start + 2.0).await;
        assert!(app.player.position() < start + 6.0 && app.player.playing());
        until("an answer to the question if we are still there", || noted("chromecast", "PONG").is_some()).await;

        app.player.seek(20.0);
        until("the jump", || noted("chromecast", "SEEK").is_some_and(|s| s["currentTime"] == 20.0)).await;
        until("the new place", || app.player.position() > 20.5).await;
        app.player.pause();
        until("the pause", || noted("chromecast", "PAUSE").is_some()).await;
        let at = app.player.position();
        assert!(near(app.book(b.id).unwrap().position, at, 0.5), "saved on pause as always");
        pause(1500).await;
        assert!(near(app.player.position(), at, 1.2) && !app.player.playing());
        pause(2000).await;
        // somebody uses the remote control of the TV
        devices("/set?device=chromecast&state=playing");
        until("following the TV", || app.player.playing()).await;
        devices("/set?device=chromecast&state=paused");
        until("following the TV", || !app.player.playing()).await;

        // the network was away for a moment: a new connection to the same player
        devices("/set?device=chromecast&cut=1");
        devices("/log");
        // another speed comes as a stream
        app.player.play();
        until("the sound", || noted("chromecast", "PLAY").is_some()).await;
        devices("/log");
        let at = app.player.position();
        app.set_rate(2.0);
        until("the stream", || noted("chromecast", "fetched").is_some_and(|f| f["path"] == "stream")).await;
        assert_eq!(noted("chromecast", "fetched").unwrap()["type"], "audio/mpeg");
        let start = Instant::now();
        until("twice as fast", || app.player.position() > at + 7.0).await;
        assert!(start.elapsed() > Duration::from_millis(2500) && start.elapsed() < Duration::from_secs(6));
        app.player.set_fade(0.5);
        until("a lower volume", || noted("chromecast", "SET_VOLUME").is_some_and(|v| v["volume"]["level"] == 0.4))
            .await;
        app.player.set_fade(1.0);
        until("the volume before", || noted("chromecast", "SET_VOLUME").is_some_and(|v| v["volume"]["level"] == 0.8))
            .await;

        // back to this computer
        let at = app.player.position();
        app.player.stop_casting();
        assert!(app.player.cast_name().is_none() && app.player.playing());
        until("the sound here", || app.player.position() > at + 0.5).await;
        assert!(app.player.position() < at + 5.0);
        until("the end there", || noted("chromecast", "STOP").is_some()).await;
        until("the end of the line", || noted("chromecast", "hung up").is_some()).await;
    });
}

fn chromecast_goes_through_the_files() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/log");
        let b = find(&app.db, "Lantern Keeper");
        app.play_book(&b, Some(60.0), true);
        play_on(&app, &w, "Living Room").await;
        until("the file", || noted("chromecast", "fetched").is_some()).await;
        until("the place", || app.player.position() > 61.0).await;
        devices("/log");
        devices("/set?device=chromecast&finished=1");
        until("the last file", || noted("chromecast", "LOAD").is_some_and(|l| l["currentTime"] == 0.0)).await;
        until("its sound", || app.player.position() > b.tracks[3].offset + 0.5).await;
        assert_eq!(app.player.chapter_index(), Some(3));
        // a jump back into another file
        app.player.seek(30.0);
        until("the second file", || {
            noted("chromecast", "LOAD")
                .is_some_and(|l| near(l["currentTime"].as_f64().unwrap(), 30.0 - b.tracks[1].offset, 0.01))
        })
        .await;
        app.player.seek(b.duration - 5.0);
        until("the last file", || app.player.position() > b.duration - 4.5).await;
        // closed on the TV: paused here, and it can go on there
        devices("/log");
        devices("/set?device=chromecast&closed=1");
        until("the pause", || !app.player.playing()).await;
        assert!(app.player.position() > b.duration - 5.0);
        app.player.play();
        until("the app again", || noted("chromecast", "LAUNCH").is_some()).await;
        until("the sound", || app.player.position() > b.duration - 3.0).await;
        devices("/set?device=chromecast&finished=1");
        until("the end", || app.book(b.id).unwrap().finished).await;
        assert!(!app.player.playing() && near(app.player.position(), b.duration, 0.01));
        // quitting stops the TV as well
        app.player.seek(3.0);
        app.player.play();
        until("the sound", || app.player.position() > 4.0).await;
        devices("/log");
    });
    until_now("the TV to stop", || noted("chromecast", "STOP").is_some());
}

/// The same outside the app.
fn until_now(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(5), "waited in vain for: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn plays_on_a_roku() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/set?device=roku&limited=0&assistant=1&state=idle");
        devices("/log");
        let b = find(&app.db, "Small Hours");
        app.play_book(&b, Some(10.0), false);
        app.set_rate(2.0);
        play_on(&app, &w, "Den &amp; Roku").await;
        until("the stream", || noted("roku", "stream ended").is_some()).await;
        let (launch, file) = (noted("roku", "/launch/782875").unwrap(), noted("roku", "fetched").unwrap());
        assert_eq!((&launch["artistName"], &launch["songFormat"]), (&json!("Penny Arden"), &json!("mp3")));
        assert_eq!(
            (&file["path"], &file["type"], &file["audio"]),
            (&json!("stream"), &json!("audio/mpeg"), &json!(true))
        );
        // what is left of the 30 s, at twice the speed, with 160 kbit/s
        let bytes = noted("roku", "stream ended").unwrap()["bytes"].as_f64().unwrap();
        assert!(near(bytes / 20_000.0, 10.0, 0.5), "{bytes}");
        until("the pause it needs, as it always starts by itself", || noted("roku", "/keypress/Play").is_some())
            .await;
        assert!(near(app.player.position(), 10.0, 2.5) && !app.player.playing());
        devices("/log");
        let from = app.player.position();
        app.player.play();
        until("the place there", || app.player.position() > from + 2.0).await;
        app.player.pause();
        until("the key", || noted("roku", "/keypress/Play").is_some()).await;
        assert!(w.now_playing.root.is_mapped() && shows(&w.now_playing.root, "Playing on Den & Roku"));
        // effects are in the stream, so changing them makes a new one
        devices("/log");
        let mut fx = app.effects_for(None).0;
        fx.boost = 2.0;
        app.set_effects(&fx, true);
        until("a new stream", || noted("roku", "stream ended").is_some()).await;
        until("the pause again", || noted("roku", "/keypress/Play").is_some()).await;
        app.player.play();
        pause(1500).await;
        app.player.stop_casting();
        until("the end there", || noted("roku", "/keypress/Back").is_some()).await;
    });
}

/// How every Roku comes from the shop: it takes orders, but doesn't say where it is.
fn plays_on_a_limited_roku() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/set?device=roku&limited=1&assistant=1&state=idle");
        devices("/log");
        let b = find(&app.db, "Small Hours");
        app.play_book(&b, Some(24.0), true);
        play_on(&app, &w, "Den &amp; Roku").await;
        until("the stream", || noted("roku", "fetched").is_some()).await;
        let from = app.player.position();
        until("our own clock", || app.player.position() > from + 0.7).await;
        app.player.pause();
        until("the key", || noted("roku", "/keypress/Play").is_some()).await;
        let at = app.player.position();
        pause(1200).await;
        assert!(near(app.player.position(), at, 0.4), "{at} {}", app.player.position());
        app.player.play();
        until("the end", || app.book(b.id).unwrap().finished).await;
        app.player.stop_casting();
        // without the channel the listener is told what to do
        devices("/set?device=roku&limited=1&assistant=0");
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(24.0), true);
        let told = Rc::new(std::cell::RefCell::new(String::new()));
        let t = told.clone();
        app.events.connect(move |e| {
            if let Event::PlaybackError(text) = e {
                t.replace(text.clone());
            }
        });
        play_on(&app, &w, "Den &amp; Roku").await;
        until("the advice", || told.borrow().contains("Media Assistant")).await;
        assert!(app.player.cast_name().is_none() && !app.player.playing());
        devices("/set?device=roku&limited=0&assistant=1&state=idle");
    });
}

fn plays_on_dlna() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/log");
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(30.0), true);
        play_on(&app, &w, "Kitchen &lt;Speaker&gt;").await;
        until("the sound there", || noted("dlna", "Play").is_some()).await;
        let about = noted("dlna", "SetAVTransportURI").unwrap()["about"].to_string();
        assert!(
            about.contains("Quiet Orbit") && about.contains("Mara Ellison") && about.contains("/stream/"),
            "{about}"
        );
        assert_eq!(noted("dlna", "fetched").unwrap()["audio"], true);
        let from = app.player.position();
        until("the place there", || app.player.position() > from + 2.0).await;
        app.player.set_fade(0.5);
        until("half as loud", || noted("dlna", "SetVolume").is_some_and(|v| v["volume"] == 20)).await;
        app.player.set_fade(1.0);
        until("as before", || noted("dlna", "SetVolume").is_some_and(|v| v["volume"] == 40)).await;
        app.player.pause();
        until("the pause", || noted("dlna", "Pause").is_some()).await;
        // from one device to the next, without a word from here
        play_on(&app, &w, "Living Room").await;
        until("the other device", || app.player.cast_name().is_some_and(|n| n == "Living Room")).await;
        until("the end there", || noted("dlna", "Stop").is_some()).await;
        until("the file", || noted("chromecast", "fetched").is_some()).await;
        assert_eq!(noted("chromecast", "LOAD").unwrap()["autoplay"], false);
        assert!(!app.player.playing() && app.player.position() > from + 1.5);
    });
}

fn plays_over_airplay() {
    scanned();
    let folder = Dirs::from_env().data;
    let owntone = folder.join("owntone/fake.log");
    let told = move |what: &str| {
        let text = std::fs::read_to_string(&owntone).unwrap_or_default();
        let mut lines = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).rev();
        lines.find(|e| e["what"] == what)
    };
    let last = told.clone();
    with_app(&[], move |app, w| async move {
        devices("/log");
        let b = find(&app.db, "Lantern Keeper");
        app.play_book(&b, Some(5.0), true);
        let answer = async |code: &str, response: &str| {
            until("the question", || w.window.visible_dialog().is_some()).await;
            let dialog = w.window.visible_dialog().unwrap();
            let entry = descendants(dialog.upcast_ref()).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok());
            entry.unwrap().set_text(code);
            dialog.emit_by_name_with_details::<()>("response", glib::Quark::from_str(response), &[&response]);
            dialog.force_close();
            until("no dialog", || w.window.visible_dialog().is_none()).await;
            until("the end of it", || app.cast.connecting().is_none()).await;
        };
        play_on(&app, &w, "Bedroom TV").await;
        until("the code on the TV", || noted("airplay", "shows a code").is_some()).await;
        answer("0123", "cancel").await;
        assert!(app.player.cast_name().is_none() && app.player.playing());
        play_on(&app, &w, "Bedroom TV").await;
        answer("4321", "pair").await;
        assert!(noted("airplay", "wrong code").is_some() && app.player.cast_name().is_none());
        assert!(!folder.join("airplay-pairings.json").exists());
        play_on(&app, &w, "Bedroom TV").await;
        answer("0123", "pair").await;
        let paired = noted("airplay", "paired").unwrap();
        assert_eq!(paired["id"], "929D3B75E92FEDA6");
        let file = std::fs::read(folder.join("airplay-pairings.json")).unwrap();
        let entry = serde_json::from_slice::<Value>(&file).unwrap()["AA:BB:CC:00:11:22"].clone();
        let key = entry["auth_key"].as_str().unwrap();
        assert!(key.len() == 192 && key.ends_with(paired["key"].as_str().unwrap()) && entry["name"] == "Bedroom TV");
        assert_eq!(key[64..128], *paired["controller"].as_str().unwrap());

        until("the device", || app.player.cast_name().is_some_and(|n| n == "Bedroom TV")).await;
        let start = told("started").unwrap();
        assert_eq!(start["speakers"], json!([[187_723_558_162_722u64, "Bedroom TV", key]]));
        assert_eq!(start["devices"], json!(["Bedroom TV"]));
        assert_eq!(told("PUT /outputs/set").unwrap()["body"], json!({"outputs": ["187723558162722"]}));
        until("the title", || told("minm").is_some()).await;
        assert_eq!(
            (&told("asal").unwrap()["value"], &told("asar").unwrap()["value"]),
            (&json!("The Lantern Keeper"), &json!("Jonah Pike"))
        );
        until("the cover", || told("PICT").is_some_and(|p| p["value"] == "ffd8ffe0")).await;
        until("the cover for later", || folder.join("owntone/music/lectern.jpg").exists()).await;
        // another picture in the same file, and then another file
        let first = told("PICT").unwrap();
        let beside = || std::fs::read(folder.join("owntone/music/lectern.jpg")).unwrap_or_default();
        let before = beside();
        paint(b.cover_path.as_ref().unwrap().as_ref(), 0x1010_f0ff);
        app.scan(false);
        until("the replaced cover", || told("PICT").is_some_and(|p| p["sum"] != first["sum"])).await;
        until("the replaced cover for later", || beside() != before).await;
        let (second, before) = (told("PICT").unwrap(), beside());
        let other = books().join("other.jpg");
        paint(&other, 0xf010_10ff);
        app.choose_cover(&b, &other);
        until("the chosen cover", || told("PICT").is_some_and(|p| p["sum"] != second["sum"])).await;
        until("the chosen cover for later", || beside() != before).await;
        let time = |p: &Value| p["time"].as_f64().unwrap();
        let third = told("PICT").unwrap();
        assert!(time(&second) - time(&first) > 3.5 && time(&third) - time(&second) > 3.5, "too soon for OwnTone");
        // what is heard lags behind what is made
        let at = app.player.position();
        until("the place there", || app.player.position() > at + 3.0).await;
        app.player.pause();
        until("the pause", || told("PUT /player/pause").is_some()).await;
        let at = app.player.position();
        pause(700).await;
        assert!(near(app.player.position(), at, 0.05));
        app.player.seek(60.0);
        until("the flush", || told("pfls").is_some()).await;
        app.player.play();
        until("going on", || told("PUT /player/play").is_some()).await;
        until("the other title", || told("minm").is_some_and(|t| t["value"] == json!(b.chapters[2].title))).await;
        app.player.set_fade(0.5);
        until("half as loud", || told("PUT /outputs/187723558162722").is_some_and(|v| v["body"]["volume"] == 30))
            .await;
        app.player.set_fade(1.0);
        until("as before", || told("PUT /outputs/187723558162722").is_some_and(|v| v["body"]["volume"] == 60)).await;
        let at = app.player.position();
        app.player.stop_casting();
        until("the sound here", || app.player.position() > at + 0.4).await;
        until("the end of OwnTone", || told("ended").is_some()).await;
        assert!(told("ended").unwrap()["loud"].as_i64() > Some(500), "there was sound in the pipe");
        // again, now without a code; then OwnTone dies
        play_on(&app, &w, "Bedroom TV").await;
        until("the device", || app.player.cast_name().is_some()).await;
        assert!(w.window.visible_dialog().is_none());
        let lost = Rc::new(Cell::new(false));
        let l = lost.clone();
        app.events.connect(move |e| {
            l.set(l.get() || matches!(e, Event::PlaybackError(t) if t.contains("Lost the connection")))
        });
        let pid = told("started").unwrap()["pid"].to_string();
        std::process::Command::new("kill").arg(pid).status().unwrap();
        until("the message", || lost.get()).await;
        assert!(app.player.cast_name().is_none() && !app.player.playing());
        // and once more: quitting ends it
        play_on(&app, &w, "Bedroom TV").await;
        until("the device", || app.player.cast_name().is_some()).await;
        std::fs::remove_file(folder.join("owntone/fake.log")).unwrap();
    });
    assert!(last("ended").is_some(), "OwnTone runs on");
}

fn device_that_cannot_reach_us() {
    scanned();
    with_app(&[], |app, w| async move {
        devices("/set?device=dlna&deaf=1");
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(30.0), true);
        play_on(&app, &w, "Kitchen &lt;Speaker&gt;").await;
        until("the device", || app.player.cast_name().is_some()).await;
        let told = || labels(&w.window).into_iter().find(|l| l.contains("reach this computer"));
        until("the advice", || told().is_some()).await;
        let text = told().unwrap();
        assert!(text.contains("8765"), "{text}");
        if text.contains("your firewall") {
            gtk::prelude::ActionGroupExt::activate_action(&app.gtk, "copy-firewall-fix", None);
            let rule = w.window.clipboard().read_text_future().await.unwrap().unwrap();
            assert!(rule.starts_with("sudo ") && rule.contains("8765"), "{rule}");
        }
        devices("/set?device=dlna&deaf=0&state=idle");
    });
}
