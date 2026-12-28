//! The main window: the library with the small player below it, and Now Playing sliding over both.
use crate::app::Lectern;
use crate::events::Event;
use crate::ui::detail::{BookPage, tag};
use crate::ui::dialogs;
use crate::ui::library::Library;
use crate::ui::nowplaying::{MiniPlayer, NowPlaying};
use crate::ui::widgets::on_screen;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use lectern_core::consts::{APP_ID, APP_NAME, VERSION, home};
use lectern_core::models::{Book, Kind};
use lectern_core::text::casefold;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// The name of a menu entry's action for one book. The number has to be marked as the 64-bit kind the action takes.
pub fn book_action(name: &str, id: i64) -> String {
    format!("win.{name}(int64 {id})")
}

/// Tiling desktops decide about size and place of windows themselves.
fn tiling() -> bool {
    let set = |v: &str| std::env::var_os(v).is_some_and(|v| !v.is_empty());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET", "I3SOCK"].into_iter().any(set)
        || ["hyprland", "sway", "river", "niri", "i3", "dwl", "qtile", "bspwm"].iter().any(|t| desktop.contains(t))
}

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
    pub app: Rc<Lectern>,
    pub nav: adw::NavigationView,
    pub library: Rc<Library>,
    pub now_playing: Rc<NowPlaying>,
    pub mini: Rc<MiniPlayer>,
    main: adw::ToolbarView,
    stack: gtk::Stack,
    toasts: adw::ToastOverlay,
    /// The open book page.
    pub book_page: RefCell<Option<Rc<BookPage>>>,
}

impl MainWindow {
    pub fn new(app: &Rc<Lectern>) -> Rc<Self> {
        let size = app.setting("window_size");
        let side = |i: usize, default: i64| size[i].as_i64().filter(|s| *s > 0).unwrap_or(default) as i32;
        let window = adw::ApplicationWindow::builder().application(&app.gtk).title(APP_NAME);
        let window = window.default_width(side(0, 1100)).default_height(side(1, 760)).build();
        window.set_size_request(360, 340); // tiling desktops make windows this low
        if app.flag("window_maximized") && !tiling() {
            window.maximize();
        }
        let me = Rc::new_cyclic(|me: &std::rc::Weak<Self>| {
            let with = |f: fn(&Rc<Self>)| {
                let me = me.clone();
                move || {
                    if let Some(me) = me.upgrade() {
                        f(&me);
                    }
                }
            };
            let m = me.clone();
            let library = Library::new(app, move |b| {
                if let Some(me) = m.upgrade() {
                    me.show_book(b);
                }
            });
            let details = with(|me| {
                if let Some(b) = me.app.player.book() {
                    me.close_now_playing();
                    me.show_book(&b);
                }
            });
            let now_playing = NowPlaying::new(app, with(Self::close_now_playing), details);
            let nav = adw::NavigationView::new();
            nav.add(&library.page);
            let mini = MiniPlayer::new(app);
            let main = adw::ToolbarView::builder().content(&nav).bottom_bar_style(adw::ToolbarStyle::RaisedBorder);
            let main = main.build();
            main.add_bottom_bar(&mini.root);
            let stack = gtk::Stack::builder().transition_duration(320).build();
            stack.add_named(&main, Some("library"));
            stack.add_named(&now_playing.root, Some("now"));
            let toasts = adw::ToastOverlay::new();
            toasts.set_child(Some(&stack));
            window.set_content(Some(&toasts));
            Self {
                window,
                app: app.clone(),
                nav,
                library,
                now_playing,
                mini,
                main,
                stack,
                toasts,
                book_page: RefCell::default(),
            }
        });
        me.connect();
        me.add_actions();
        if std::env::var_os("LECTERN_SCREENSHOT").is_some() {
            if let Some(s) = gtk::Settings::default() {
                s.set_gtk_enable_animations(false); // nothing drives them on a display without a screen
            }
            let m = me.clone();
            glib::timeout_add_local_once(Duration::from_millis(1500), move || m.screenshot());
        }
        me
    }

    fn connect(self: &Rc<Self>) {
        self.main.set_reveal_bottom_bars(self.app.player.book().is_some());
        let me = self.clone();
        self.app.events.connect(move |e| {
            if matches!(e, Event::Book) {
                me.main.set_reveal_bottom_bars(me.app.player.book().is_some());
            }
        });
        let me = Rc::downgrade(self);
        self.nav.connect_popped(move |_, left| {
            if let Some(me) = me.upgrade()
                && me.book_page.borrow().as_ref().is_some_and(|p| p.page == *left)
                && let Some(page) = me.book_page.take()
            {
                page.close();
            }
        });
        self.mini.root.set_cursor_from_name(Some("pointer"));
        let click = gtk::GestureClick::new();
        let me = Rc::downgrade(self);
        click.connect_released(move |_, _, x, y| {
            if let Some(me) = me.upgrade() {
                me.on_mini_clicked(x, y);
            }
        });
        self.mini.root.add_controller(click);
        if let Ok(condition) = adw::BreakpointCondition::parse("max-width: 500sp") {
            let narrow = adw::Breakpoint::new(condition);
            narrow.add_setter(&self.library.view_toggle, "visible", Some(&false.to_value()));
            let l = self.library.clone();
            narrow.connect_apply(move |_| l.set_compact(true));
            let l = self.library.clone();
            narrow.connect_unapply(move |_| l.set_compact(false));
            self.window.add_breakpoint(narrow);
        }
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let me = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            me.upgrade().map_or(glib::Propagation::Proceed, |me| me.on_key(key, state))
        });
        self.window.add_controller(keys);
        let motion = gtk::EventControllerMotion::new();
        let screen = self.app.screen.clone();
        motion.connect_motion(move |_, _, _| screen.user_active());
        self.window.add_controller(motion);
        let me = Rc::downgrade(self);
        self.window.connect_close_request(move |_| match me.upgrade() {
            Some(me) => me.on_close(),
            None => glib::Propagation::Proceed,
        });
        // nothing is drawn while minimized or covered; catch up when shown again
        let me = Rc::downgrade(self);
        self.window.connect_realize(move |w| {
            let Some(surface) = w.surface().and_then(|s| s.downcast::<gdk::Toplevel>().ok()) else { return };
            let me = me.clone();
            surface.connect_state_notify(move |_| {
                if let Some(me) = me.upgrade().filter(|me| on_screen(&me.window)) {
                    me.catch_up();
                }
            });
        });
    }

    fn catch_up(&self) {
        let pos = self.app.player.position();
        self.now_playing.sync_position(pos);
        self.mini.sync_position(pos, true);
        self.library.sync_progress();
        if let Some(page) = self.book_page.borrow().as_ref() {
            page.sync_progress();
        }
    }

    // --------------------------------------------------------------- actions
    fn add_actions(self: &Rc<Self>) {
        let add = |name: &str, f: fn(&Rc<Self>, &Book)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
            let me = Rc::downgrade(self);
            action.connect_activate(move |_, id| {
                let book = id.and_then(glib::Variant::get::<i64>);
                if let Some(me) = me.upgrade()
                    && let Some(b) = book.and_then(|id| me.app.book(id))
                {
                    f(&me, &b);
                }
            });
            self.window.add_action(&action);
        };
        add("play-book", |me, b| me.app.play_book(b, None, true));
        add("toggle-finished", |me, b| me.app.mark_finished(b, !b.finished));
        add("edit-book", |me, b| dialogs::edit_details(&me.app, b).present(Some(&me.window)));
        add("cover-from-file", |me, b| {
            let images = gtk::FileFilter::new();
            images.set_name(Some("Images"));
            images.add_mime_type("image/*");
            let filters = gio::ListStore::from_iter([images]);
            let dialog = gtk::FileDialog::builder().title("Choose Cover Image").filters(&filters);
            let dialog = dialog.initial_folder(&gio::File::for_path(b.folder())).build();
            let (app, b) = (me.app.clone(), b.clone());
            dialog.open(Some(&me.window), gio::Cancellable::NONE, move |file| {
                if let Some(path) = file.ok().and_then(|f| f.path()) {
                    app.choose_cover(&b, &path);
                }
            });
        });
        add("reset-progress", |me, b| me.app.reset_progress(b));
        add("open-folder", |me, b| {
            let file = gio::File::for_path(if b.kind == Kind::File { &b.path } else { b.folder() });
            let launcher = gtk::FileLauncher::new(Some(&file));
            let report = |r: Result<(), glib::Error>| {
                if let Err(e) = r {
                    log::info!("cannot open the folder: {}", e.message());
                }
            };
            if b.kind == Kind::File {
                launcher.open_containing_folder(Some(&me.window), gio::Cancellable::NONE, report);
            } else {
                launcher.launch(Some(&me.window), gio::Cancellable::NONE, report);
            }
        });
        let search = gio::SimpleAction::new("search", None);
        let me = Rc::downgrade(self);
        search.connect_activate(move |_, _| {
            if let Some(me) = me.upgrade() {
                me.close_now_playing();
                me.nav.pop_to_tag("library");
                me.library.focus_search();
            }
        });
        self.window.add_action(&search);
        self.app.gtk.set_accels_for_action("win.search", &["<Control>f"]);
    }

    pub fn show_book(&self, b: &Book) {
        let tag = tag(b.id);
        if self.nav.find_page(&tag).is_some() {
            self.nav.pop_to_tag(&tag);
            return;
        }
        if self.nav.visible_page().as_ref() != Some(&self.library.page) {
            self.nav.pop_to_tag("library");
        }
        let page = BookPage::new(&self.app, b.clone());
        self.nav.push(&page.page);
        self.book_page.replace(Some(page));
    }

    pub fn now_playing_open(&self) -> bool {
        self.stack.visible_child_name().is_some_and(|n| n == "now")
    }

    pub fn open_now_playing(&self) {
        if self.app.player.book().is_some() && !self.now_playing_open() {
            self.stack.set_transition_type(gtk::StackTransitionType::OverUp);
            self.stack.set_visible_child_name("now");
        }
    }

    pub fn close_now_playing(self: &Rc<Self>) {
        if self.now_playing_open() {
            self.stack.set_transition_type(gtk::StackTransitionType::UnderDown);
            self.stack.set_visible_child_name("library");
        }
    }

    /// Anywhere but on a button opens Now Playing.
    fn on_mini_clicked(&self, x: f64, y: f64) {
        let mut target = self.mini.root.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(w) = target.filter(|w| w != self.mini.root.upcast_ref::<gtk::Widget>()) {
            if w.is::<gtk::Button>() {
                return;
            }
            target = w.parent();
        }
        self.open_now_playing();
    }

    pub fn refresh_skips(&self) {
        self.now_playing.refresh_skips();
        self.mini.refresh_skips();
    }

    pub fn choose_folder(&self, done: impl Fn() + 'static) {
        let default = home().join("Audiobooks");
        let start = gio::File::for_path(if default.is_dir() { default } else { home() });
        let dialog = gtk::FileDialog::builder().title("Choose Audiobook Folder").initial_folder(&start).build();
        let app = self.app.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |folder| {
            if let Some(path) = folder.ok().and_then(|f| f.path()) {
                app.add_folder(&path);
                done();
            }
        });
    }

    pub fn show_preferences(self: &Rc<Self>) {
        dialogs::preferences(&self.app, self).present(Some(&self.window));
    }

    pub fn show_stats(self: &Rc<Self>) {
        dialogs::statistics(&self.app).present(Some(&self.window));
    }

    pub fn show_sleep_timer(self: &Rc<Self>) {
        if self.window.visible_dialog().is_none() {
            dialogs::sleep_timer(&self.app).present(Some(&self.window));
        }
    }

    pub fn show_shortcuts(self: &Rc<Self>) {
        let dialog = adw::ShortcutsDialog::new();
        let playback = [
            ("Play / Pause", "space"),
            ("Skip Back", "Left"),
            ("Skip Forward", "Right"),
            ("Sleep Timer", "<Control>t"),
            ("Turn Off Screen", "<Control>b"),
            ("Add Bookmark", "<Control>d"),
            ("Undo Jump", "<Control>z"),
        ];
        let library = [
            ("Search", "<Control>f"),
            ("Rescan Library", "<Control>r"),
            ("Preferences", "<Control>comma"),
            ("Keyboard Shortcuts", "<Control>question"),
            ("Quit", "<Control>q"),
        ];
        for (title, items) in [("Playback", &playback[..]), ("Library", &library[..])] {
            let section = adw::ShortcutsSection::new(Some(title));
            items.iter().for_each(|(t, keys)| section.add(adw::ShortcutsItem::new(t, keys)));
            dialog.add(section);
        }
        dialog.present(Some(&self.window));
    }

    pub fn show_about(self: &Rc<Self>) {
        let about = adw::AboutDialog::builder().application_name(APP_NAME).application_icon(APP_ID).version(VERSION);
        let about = about.developer_name("Lectern contributors").license_type(gtk::License::Gpl30);
        let about = about.comments("A calm audiobook player for Linux").website("https://github.com/dork40/lectern");
        about.build().present(Some(&self.window));
    }

    /// `button`: its text and action.
    pub fn toast(&self, text: &str, button: Option<(&str, &str)>) {
        let toast = adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(4).build();
        if let Some((label, action)) = button {
            toast.set_button_label(Some(label));
            toast.set_action_name(Some(action));
        }
        self.toasts.add_toast(toast);
    }

    // ----------------------------------------------------------------- input
    pub fn on_key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        use gdk::ModifierType as M;
        self.app.screen.user_active();
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let typing = focus.as_ref().is_some_and(|f| f.is::<gtk::Editable>());
        let with_modifier = state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK);
        if with_modifier || typing || self.window.visible_dialog().is_some() {
            return glib::Propagation::Proceed;
        }
        let loaded = self.app.player.book().is_some();
        let on_slider = focus.is_some_and(|f| f.is::<gtk::Range>());
        let fine = state.contains(M::SHIFT_MASK);
        match key {
            gdk::Key::space => self.app.toggle(),
            gdk::Key::Escape if self.now_playing_open() => self.close_now_playing(),
            _ if on_slider => return glib::Propagation::Proceed,
            gdk::Key::Left if loaded => {
                self.app.player.skip(-self.app.number(if fine { "fine_skip" } else { "skip_back" }));
            }
            gdk::Key::Right if loaded => {
                self.app.player.skip(self.app.number(if fine { "fine_skip" } else { "skip_forward" }));
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn on_close(&self) -> glib::Propagation {
        if !tiling() {
            if !self.window.is_maximized() {
                self.app.set_setting("window_size", json!([self.window.width(), self.window.height()]));
            }
            self.app.set_setting("window_maximized", json!(self.window.is_maximized()));
        }
        if self.app.player.playing() && self.app.flag("background_playback") {
            self.window.set_visible(false);
            self.app.keep_playing_in_background();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }

    // ----------------------------------------------------------- screenshots
    /// LECTERN_SCREENSHOT=out.png [LECTERN_VIEW=nowplaying|book:<id or title>|sleep|prefs|stats|search]
    fn screenshot(self: Rc<Self>) {
        let env = |v: &str| std::env::var(v).unwrap_or_default();
        if !env("LECTERN_FULLSCREEN").is_empty() {
            self.window.fullscreen();
        }
        if !env("LECTERN_FILTER").is_empty() {
            self.library.filters.set_active_name(Some(&env("LECTERN_FILTER")));
        }
        let view = env("LECTERN_VIEW");
        match view.as_str() {
            "nowplaying" => self.open_now_playing(),
            "sleep" => self.show_sleep_timer(),
            "prefs" => self.show_preferences(),
            "stats" => self.show_stats(),
            "search" => {
                self.library.focus_search();
                self.library.search.set_text(&env("LECTERN_QUERY"));
            }
            _ => {
                if let Some(name) = view.strip_prefix("book:") {
                    let id = name.parse::<i64>().ok();
                    let wanted = |b: &Book| Some(b.id) == id || casefold(&b.title).contains(&casefold(name));
                    if let Some(b) = self.app.books().iter().find(|b| wanted(b)) {
                        self.show_book(b);
                    }
                }
            }
        }
        let wait = env("LECTERN_DELAY").parse().unwrap_or(2500);
        glib::timeout_add_local_once(Duration::from_millis(wait), move || {
            if let Err(e) = self.save_picture(&env("LECTERN_SCREENSHOT")) {
                log::error!("no screenshot: {e}");
            }
            self.app.gtk.quit();
        });
    }

    /// What the window shows, as a picture.
    pub fn save_picture(&self, path: &str) -> Result<(), glib::BoolError> {
        let (w, h) = (self.window.width(), self.window.height());
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(&self.window)).snapshot(&snapshot, w.into(), h.into());
        let node = snapshot.to_node().ok_or(glib::bool_error!("nothing to draw"))?;
        let renderer = self.window.renderer().ok_or(glib::bool_error!("no renderer"))?;
        let area = gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
        renderer.render_texture(&node, Some(&area)).save_to_png(path)
    }
}
