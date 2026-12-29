//! Controls that open from buttons, and what happens to the loaded book when its files change.
use super::*;

fn menu_button(w: &MainWindow, tip: &str) -> gtk::MenuButton {
    let all = descendants(w.now_playing.root.upcast_ref()).into_iter();
    let mut all = all.filter_map(|w| w.downcast::<gtk::MenuButton>().ok());
    all.find(|b| b.tooltip_text().is_some_and(|t| t == tip)).expect("the button")
}

async fn open(b: &gtk::MenuButton) -> gtk::Popover {
    b.popup();
    let popover = b.popover().unwrap();
    until("the popover", || popover.is_mapped()).await;
    popover
}

fn switch(p: &gtk::Popover, title: &str) -> adw::SwitchRow {
    let mut all = descendants(p.upcast_ref()).into_iter().filter_map(|w| w.downcast::<adw::SwitchRow>().ok());
    all.find(|r| r.title() == title).expect("the switch")
}

pub fn speed_and_skip_silence_button() {
    scanned();
    with_app(&[], |app, w| async move {
        app.play_book(&find(&app.db, "Quiet Orbit"), Some(10.0), false);
        w.open_now_playing();
        until("the page", || w.now_playing.root.is_mapped()).await;
        let button = menu_button(&w, "Playback Speed");
        let popover = open(&button).await;
        buttons(&popover, "1.25×").emit_clicked();
        assert_eq!((app.player.rate(), button.label().unwrap().as_str()), (1.25, "1.25×"));
        let all = descendants(popover.upcast_ref());
        let scale = all.iter().find_map(|w| w.downcast_ref::<gtk::Scale>()).unwrap();
        assert_eq!(scale.value(), 1.25);
        scale.set_value(1.73);
        assert_eq!(app.player.rate(), 1.75, "in steps of 0.05");
        assert_eq!(app.setting("rate"), json!(1.75));
        assert!(!app.flag("skip_silence"));
        switch(&popover, "Skip Silence").set_active(true);
        assert_eq!(app.setting("skip_silence"), json!(true));
    });
    assert_eq!(db().setting("skip_silence"), json!(true));
}

pub fn effects_button() {
    scanned();
    with_app(&[], |app, w| async move {
        let b = find(&app.db, "Quiet Orbit");
        app.play_book(&b, Some(10.0), false);
        w.open_now_playing();
        until("the page", || w.now_playing.root.is_mapped()).await;
        let button = menu_button(&w, "Audio Boost & Effects");
        let popover = open(&button).await;
        let scales: Vec<gtk::Scale> =
            descendants(popover.upcast_ref()).into_iter().filter_map(|w| w.downcast().ok()).collect();
        // boost, pitch, bass, treble and six bands
        assert_eq!(scales.len(), 10);
        let now = || app.effects_for(app.player.book().as_deref());
        scales[0].set_value(180.0);
        switch(&popover, "Voice Clarity").set_active(true);
        switch(&popover, "Night Mode").set_active(true);
        assert_eq!((now().0.boost, now().0.voice_clarity, now().0.night_mode, now().1), (1.8, true, true, false));
        assert!(button.has_css_class("accent"), "it shows that something is on");
        assert_eq!(app.setting("audio_global")["boost"], json!(1.8));
        switch(&popover, "Only for This Book").set_active(true);
        scales[1].set_value(2.3);
        scales[2].set_value(-3.0);
        scales[3].set_value(4.0);
        assert!(!scales[4].is_mapped(), "the bands are hidden until they are switched on");
        switch(&popover, "Equalizer").set_active(true);
        until("the bands", || scales[4].is_mapped()).await;
        scales[9].set_value(12.0);
        let (s, own) = now();
        assert_eq!((s.pitch, s.bass, s.treble, s.eq, own), (2.5, -3, 4, [0, 0, 0, 0, 0, 12], true));
        assert_eq!(app.book(b.id).unwrap().audio.unwrap()["treble"], json!(4));
        assert_eq!(app.setting("audio_global")["treble"], json!(0), "the other books keep theirs");
        buttons(&popover, "Reset").emit_clicked();
        assert!(now().0.tone_neutral() && now().0.boost == 1.8);
        // another book shows the settings for all
        app.play_book(&find(&app.db, "Small Hours"), None, false);
        assert!(!switch(&popover, "Only for This Book").is_active() && scales[0].value() == 180.0);
    });
}

pub fn menu_on_a_tile() {
    scanned();
    with_app(&[], |app, w| async move {
        until("the books", || shows(&w.library.content, "Small Hours")).await;
        let b = find(&app.db, "Small Hours");
        let tiles = descendants(w.library.content.upcast_ref()).into_iter();
        let tile =
            tiles.filter_map(|w| w.downcast::<gtk::FlowBoxChild>().ok()).find(|t| shows(t, "Small Hours")).unwrap();
        let clicks = tile.observe_controllers();
        let clicks = (0..clicks.n_items()).filter_map(|i| clicks.item(i).and_downcast::<gtk::GestureClick>());
        let right = clicks.into_iter().find(|c| c.button() == 3).unwrap();
        let menu = || descendants(tile.upcast_ref()).into_iter().find_map(|w| w.downcast::<gtk::PopoverMenu>().ok());
        right.emit_by_name::<()>("pressed", &[&1i32, &20.0f64, &20.0f64]);
        until("the menu", || menu().is_some_and(|m| m.is_mapped())).await;
        let m = menu().unwrap();
        for entry in ["Play", "Mark as Finished", "Find Cover…", "Edit Details…"] {
            assert!(shows(&m, entry), "{entry} in {:?}", labels(&m));
        }
        // the entries are buttons of a kind GTK keeps to itself; grey ones do nothing
        let all = descendants(m.upcast_ref());
        let entry =
            all.iter().find(|w| w.type_().name() == "GtkModelButton" && shows(*w, "Mark as Finished")).unwrap();
        assert!(entry.is_sensitive());
        entry.emit_by_name::<()>("clicked", &[]);
        until("the mark", || app.book(b.id).unwrap().finished).await;
        until("no menu", || menu().is_none_or(|m| !m.is_mapped())).await;
        // the list was made anew, so look for the tile again
        until("the tile", || shows(&w.library.content, "Small Hours")).await;
    });
}

pub fn loaded_book_follows_its_files() {
    scanned();
    with_app(&[], |app, w| async move {
        let b = find(&app.db, "Small Hours");
        app.play_book(&b, Some(12.0), true);
        w.open_now_playing();
        until("the sound", || app.player.position() > 12.3).await;
        std::fs::write(b.path.replace(".flac", ".chapters.txt"), "00:00 First\n00:11 Second\n00:28 Third\n").unwrap();
        until("the chapters", || app.player.book().unwrap().chapters.len() == 3).await;
        assert_eq!(app.player.chapter().unwrap().title, "Second");
        assert!(app.player.playing() && app.player.position() > 12.3, "it plays on");
        until("the title", || labels(&w.now_playing.root).iter().any(|l| l.contains("Second"))).await;
        // a cover beside it
        assert!(b.cover_path.is_none());
        let image = gdk::gdk_pixbuf::Pixbuf::new(gdk::gdk_pixbuf::Colorspace::Rgb, false, 8, 60, 60).unwrap();
        image.fill(0x2060_a0ff);
        image.savev(b.path.replace(".flac", ".png"), "png", &[]).unwrap();
        until("the cover", || {
            app.player.book().unwrap().cover_path.as_ref().is_some_and(|c| c.ends_with("Small Hours.png"))
        })
        .await;
        until("the picture", || w.now_playing.cover.has_picture()).await;
        assert!(app.player.playing());
    });
}

pub fn progress_of_a_scan() {
    scanned();
    with_app(&[], |app, w| async move {
        let text = "Scanning library… 30 of 120";
        app.events.emit(&Event::ScanStarted);
        app.events.emit(&Event::ScanProgress(30, 120));
        until("the text", || shows(&w.library.page, text)).await;
        let bars = descendants(w.library.page.upcast_ref()).into_iter();
        let mut bars = bars.filter_map(|w| w.downcast::<gtk::ProgressBar>().ok()).filter(|b| b.is_mapped());
        assert!(bars.any(|b| b.fraction() == 0.25));
        app.events.emit(&Event::ScanFinished(Default::default()));
        until("no text", || !shows(&w.library.page, text)).await;
        // a real one says how far it is, too
        let steps = Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = steps.clone();
        app.events.connect(move |e| {
            if let Event::ScanProgress(done, total) = e {
                s.borrow_mut().push((*done, *total));
            }
        });
        app.rescan();
        until("the end", || !app.scanning()).await;
        let n = app.books().len();
        assert_eq!(steps.borrow().last(), Some(&(n, n)));
    });
}

/// Another version of the rules for scanning reads every book again, but only once.
pub fn reads_again_after_new_rules() {
    let db = scanned();
    let id = find(&db, "Quiet Orbit").id;
    let spoil = || {
        let file = rusqlite::Connection::open(Dirs::from_env().db()).unwrap();
        file.execute("UPDATE books SET narrator='of the old rules' WHERE id=?", [id]).unwrap();
    };
    spoil();
    db.save_progress(id, 44.0, None, true).unwrap();
    drop(db);
    let narrator = move |rules: serde_json::Value| {
        db_setting(rules);
        with_app(&[], |_, _| async {});
        super::db().book(id).unwrap().unwrap()
    };
    let current = json!(lectern_core::consts::SCAN_VERSION);
    assert_eq!(narrator(current.clone()).narrator, "of the old rules", "unchanged books aren't read again");
    let after = narrator(json!(1));
    assert_ne!(after.narrator, "of the old rules");
    assert_eq!(after.position, 44.0);
    assert_eq!(super::db().setting("scan_version"), current);
}

fn db_setting(rules: Value) {
    db().set_setting("scan_version", &rules).unwrap();
}
