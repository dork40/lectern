//! The library: covers in a grid or a list, Continue Listening, search, filter, sorting and grouping.
use crate::app::Lectern;
use crate::events::Event;
use crate::ui::cover::{CoverImage, version};
use crate::ui::widgets::{TimerIndicator, boxed_list, label, on_screen, play_icon, set_icon, thin_bar};
use crate::ui::window::book_action;
use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use lectern_core::consts::home;
use lectern_core::models::Book;
use lectern_core::shelf;
use lectern_core::text::strip;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// Narrowest cover in the grid, in normal and in wide windows.
const TILE_SIZES: [i32; 2] = [152, 180];

/// Setting a bar lays the window out again, so only for changes one can see.
fn set_fraction(bar: &gtk::ProgressBar, fraction: f64) {
    if (bar.fraction() - fraction).abs() >= 0.001 {
        bar.set_fraction(fraction);
    }
}

fn ellipsized(css: &[&str], text: &str) -> gtk::Label {
    let l = label(css);
    l.set_label(text);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

fn show_progress(bar: &gtk::ProgressBar, b: &Book) {
    set_fraction(bar, b.progress());
    bar.set_visible(b.progress() > 0.0 && b.progress() < 1.0);
}

/// How one book is shown somewhere in the library.
#[derive(Clone)]
enum View {
    Tile { root: gtk::FlowBoxChild, progress: gtk::ProgressBar, badge: gtk::Image, finished: Rc<Cell<bool>> },
    Row { root: adw::ActionRow, progress: gtk::ProgressBar, left: gtk::Label },
    Hero { progress: gtk::ProgressBar, left: gtk::Label, play: gtk::Button },
    Small { progress: gtk::ProgressBar },
}

impl View {
    fn tile(b: &Book, size: i32) -> Self {
        let content = column(6);
        content.add_css_class("book-tile");
        let cover = CoverImage::new(size, "", Some((f64::from(size) * 1.3).round() as i32)).fluid();
        cover.set_book(b);
        let overlay = gtk::Overlay::builder().child(&cover).build();
        let badge = gtk::Image::builder().icon_name("lectern-finished-symbolic").css_classes(["finished-badge"]);
        let badge = badge.halign(gtk::Align::End).valign(gtk::Align::Start).margin_top(8).margin_end(8).build();
        overlay.add_overlay(&badge);
        content.append(&overlay);
        let progress = thin_bar();
        content.append(&progress);
        let title = ellipsized(&["tile-title"], &b.title);
        title.set_lines(2);
        title.set_wrap(true);
        title.set_wrap_mode(pango::WrapMode::WordChar);
        let who = if b.author.is_empty() { "Unknown author" } else { &b.author };
        for l in [&title, &ellipsized(&["tile-author", "dim-label", "caption"], who)] {
            l.set_max_width_chars(1);
            content.append(l);
        }
        let root = gtk::FlowBoxChild::builder().css_classes(["book-tile-child"]).child(&content).build();
        let tip = if b.author.is_empty() { b.title.clone() } else { format!("{}\n{}", b.title, b.author) };
        root.set_tooltip_text(Some(&tip));
        let finished = Rc::new(Cell::new(b.finished));
        book_menu(&root, b.id, finished.clone());
        Self::Tile { root, progress, badge, finished }
    }

    fn row(b: &Book) -> Self {
        let mut parts = vec![if b.author.is_empty() { "Unknown author".into() } else { b.author.clone() }];
        if !b.series.is_empty() {
            parts.push(format!("{} {}", b.series, b.series_index).trim().into());
        }
        if !b.narrator.is_empty() {
            parts.push(format!("read by {}", b.narrator));
        }
        let root = adw::ActionRow::builder().activatable(true).title_lines(1).subtitle_lines(1);
        let root =
            root.title(glib::markup_escape_text(&b.title)).subtitle(glib::markup_escape_text(&parts.join(" · ")));
        let root = root.build();
        let cover = CoverImage::new(48, "small", None);
        cover.set_valign(gtk::Align::Center);
        cover.set_margin_top(6);
        cover.set_margin_bottom(6);
        cover.set_book(b);
        root.add_prefix(&cover);
        let side = column(4);
        side.set_valign(gtk::Align::Center);
        side.set_width_request(110);
        let left = label(&["caption", "dim-label", "numeric"]);
        left.set_xalign(1.0);
        let progress = thin_bar();
        side.append(&left);
        side.append(&progress);
        root.add_suffix(&side);
        Self::Row { root, progress, left }
    }

    fn update(&self, app: &Lectern, b: &Book) {
        match self {
            Self::Tile { progress, badge, finished, .. } => {
                show_progress(progress, b);
                badge.set_visible(b.finished);
                finished.set(b.finished);
            }
            Self::Row { progress, left, .. } => {
                show_progress(progress, b);
                left.set_label(&b.time_left_text());
            }
            Self::Hero { progress, left, play } => {
                set_fraction(progress, b.progress());
                left.set_label(&b.time_left_text());
                let playing = app.player.playing() && app.player.is_loaded(b.id);
                set_icon(play, play_icon(playing));
                play.set_tooltip_text(Some(if playing { "Pause" } else { "Resume" }));
            }
            Self::Small { progress } => set_fraction(progress, b.progress()),
        }
    }

    /// Take it out of the list it was in.
    fn detach(&self) {
        match self {
            Self::Tile { root, .. } => {
                if let Some(p) = root.parent().and_downcast::<gtk::FlowBox>() {
                    p.remove(root);
                }
            }
            Self::Row { root, .. } => {
                if let Some(p) = root.parent().and_downcast::<gtk::ListBox>() {
                    p.remove(root);
                }
            }
            _ => {}
        }
    }
}

fn book_menu(tile: &gtk::FlowBoxChild, id: i64, finished: Rc<Cell<bool>>) {
    let click = gtk::GestureClick::builder().button(3).build();
    let weak = tile.downgrade();
    click.connect_pressed(move |gesture, _, x, y| {
        let Some(tile) = weak.upgrade() else { return };
        let menu = gio::Menu::new();
        menu.append(Some("Play"), Some(&book_action("play-book", id)));
        let mark = if finished.get() { "Mark as Unfinished" } else { "Mark as Finished" };
        menu.append(Some(mark), Some(&book_action("toggle-finished", id)));
        menu.append(Some("Find Cover…"), Some(&book_action("find-cover", id)));
        menu.append(Some("Edit Details…"), Some(&book_action("edit-book", id)));
        let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).build();
        popover.set_parent(&tile);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent()); // its action still has to run
        });
        popover.popup();
        gesture.set_state(gtk::EventSequenceState::Claimed);
    });
    tile.add_controller(click);
}

/// What a tile or row shows of a book; it is made again when any of this changes.
type Key = (i32, i64, u64, [String; 6]);

type OpenBook = Rc<dyn Fn(&Book)>;

pub struct Library {
    pub page: adw::NavigationPage,
    app: Rc<Lectern>,
    open: OpenBook,
    books: RefCell<Vec<Book>>,
    views: RefCell<HashMap<i64, Vec<View>>>,
    cache: RefCell<HashMap<Key, View>>,
    title: adw::WindowTitle,
    pub search_button: gtk::ToggleButton,
    pub search: gtk::SearchEntry,
    pub view_toggle: adw::ToggleGroup,
    pub filters: adw::ToggleGroup,
    timer: TimerIndicator,
    strip: gtk::Box,
    scan: (gtk::Revealer, gtk::Label, gtk::ProgressBar),
    pub stack: gtk::Stack,
    no_books: adw::StatusPage,
    pub content: gtk::Box,
    wide: Cell<bool>,
    search_timer: RefCell<Option<glib::SourceId>>,
}

/// Heading, and entries with their actions.
type Section<'a> = (Option<&'a str>, &'a [(&'a str, String)]);

fn menu(sections: &[Section]) -> gio::Menu {
    let menu = gio::Menu::new();
    for (title, items) in sections {
        let section = gio::Menu::new();
        items.iter().for_each(|(label, action)| section.append(Some(label), Some(action)));
        menu.append_section(*title, &section);
    }
    menu
}

fn pill(text: &str, action: Option<&str>, suggested: bool) -> gtk::Button {
    let b = gtk::Button::builder().label(text).css_classes(["pill"]).build();
    b.set_action_name(action);
    if suggested {
        b.add_css_class("suggested-action");
    }
    b
}

fn empty_page(app: &Rc<Lectern>) -> adw::StatusPage {
    let page = adw::StatusPage::builder().icon_name("folder-music-symbolic").title("Add a Folder to Get Started");
    let page = page.description(
        "Lectern finds the audiobooks in your folders and keeps the library up to date as you add more.",
    );
    let buttons = column(12);
    buttons.set_halign(gtk::Align::Center);
    let default = home().join("Audiobooks");
    let there = default.is_dir();
    if there {
        let b = pill("Use ~/Audiobooks", None, true);
        let app = app.clone();
        b.connect_clicked(move |_| app.add_folder(&default));
        buttons.append(&b);
    }
    let text = if there { "Choose Another Folder…" } else { "Choose Folder…" };
    buttons.append(&pill(text, Some("app.add-folder"), !there));
    page.child(&buttons).build()
}

impl Library {
    pub fn new(app: &Rc<Lectern>, open: impl Fn(&Book) + 'static) -> Rc<Self> {
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let title = adw::WindowTitle::new("Library", "");
        header.set_title_widget(Some(&title));
        let search_button = gtk::ToggleButton::builder().icon_name("system-search-symbolic");
        let search_button = search_button.tooltip_text("Search (Ctrl+F)").build();
        header.pack_start(&search_button);
        let action = |a: &str| format!("app.{a}");
        let main_menu = menu(&[
            (None, &[("Add Folder…", action("add-folder")), ("Rescan Library", action("rescan"))]),
            (None, &[("Listening Stats", action("stats")), ("Turn Off Screen", action("screen-off"))]),
            (
                None,
                &[
                    ("Preferences", action("preferences")),
                    ("Keyboard Shortcuts", action("shortcuts")),
                    ("About Lectern", action("about")),
                ],
            ),
        ]);
        let button = |icon: &str, tip: &str, menu: &gio::Menu| {
            gtk::MenuButton::builder().icon_name(icon).tooltip_text(tip).menu_model(menu).build()
        };
        let main_button = button("open-menu-symbolic", "Main Menu", &main_menu);
        main_button.set_primary(true);
        header.pack_end(&main_button);
        let items = |name: &str, list: &[(&'static str, &'static str)]| -> Vec<(&'static str, String)> {
            list.iter().map(|(key, label)| (*label, format!("library.{name}::{key}"))).collect()
        };
        let sort_menu = menu(&[
            (Some("Sort By"), &items("sort", &shelf::SORTS)),
            (Some("Group By"), &items("group", &shelf::GROUPS)),
        ]);
        header.pack_end(&button("lectern-sort-symbolic", "Sort and Group", &sort_menu));
        let view_toggle = adw::ToggleGroup::builder().valign(gtk::Align::Center).css_classes(["flat"]).build();
        for (name, icon, tip) in [("grid", "view-grid-symbolic", "Grid"), ("list", "view-list-symbolic", "List")] {
            view_toggle.add(adw::Toggle::builder().name(name).icon_name(icon).tooltip(tip).build());
        }
        header.pack_end(&view_toggle);
        let timer = TimerIndicator::new(app);
        header.pack_end(&timer.stack);
        toolbar.add_top_bar(&header);

        let search = gtk::SearchEntry::builder().placeholder_text("Search title, author, narrator, series");
        let search = search.hexpand(true).build();
        let bar = gtk::SearchBar::builder().show_close_button(false);
        let bar = bar.child(&adw::Clamp::builder().maximum_size(520).child(&search).build()).build();
        bar.connect_entry(&search);
        search_button.bind_property("active", &bar, "search-mode-enabled").bidirectional().sync_create().build();
        toolbar.add_top_bar(&bar);

        let strip = column(0);
        let filters = adw::ToggleGroup::builder().halign(gtk::Align::Center).margin_top(6).margin_bottom(6);
        let filters = filters.css_classes(["round", "filters"]).build();
        for (key, label) in shelf::FILTERS {
            filters.add(adw::Toggle::builder().name(key).label(label).build());
        }
        strip.append(&filters);
        let scan_box = column(4);
        scan_box.set_margin_start(24);
        scan_box.set_margin_end(24);
        scan_box.set_margin_bottom(6);
        let scan_label = gtk::Label::builder().css_classes(["caption", "dim-label"]).build();
        let scan_bar = thin_bar();
        scan_box.append(&scan_label);
        scan_box.append(&scan_bar);
        let revealer = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideDown);
        let revealer = revealer.child(&scan_box).build();
        strip.append(&revealer);
        toolbar.add_top_bar(&strip);

        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        stack.add_named(&empty_page(app), Some("empty"));
        let no_books =
            adw::StatusPage::builder().icon_name("folder-music-symbolic").title("No Audiobooks Yet").build();
        let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).align(0.5).build();
        buttons.append(&pill("Rescan", Some("app.rescan"), false));
        buttons.append(&pill("Add Another Folder…", Some("app.add-folder"), false));
        no_books.set_child(Some(&buttons));
        stack.add_named(&no_books, Some("nobooks"));
        let no_match = adw::StatusPage::builder().icon_name("system-search-symbolic").title("No Results");
        stack.add_named(&no_match.description("Try a different search or filter").build(), Some("nomatch"));
        let content = column(24);
        content.set_margin_top(12);
        for f in [WidgetExt::set_margin_bottom, WidgetExt::set_margin_start, WidgetExt::set_margin_end] {
            f(&content, 24);
        }
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true);
        stack.add_named(&scroller.child(&content).build(), Some("library"));
        let loading = column(12);
        loading.set_valign(gtk::Align::Center);
        loading.append(&adw::Spinner::builder().width_request(48).height_request(48).build());
        let text = gtk::Label::builder().label("Looking for audiobooks…").css_classes(["dim-label"]).build();
        loading.append(&text);
        stack.add_named(&loading, Some("loading"));
        toolbar.set_content(Some(&stack));
        let bin = adw::BreakpointBin::builder().width_request(360).height_request(260).child(&toolbar).build();
        let page = adw::NavigationPage::builder().title("Library").tag("library").child(&bin).build();

        let me = Rc::new(Self {
            page,
            app: app.clone(),
            open: Rc::new(open),
            books: RefCell::default(),
            views: RefCell::default(),
            cache: RefCell::default(),
            title,
            search_button,
            search,
            view_toggle,
            filters,
            timer,
            strip,
            scan: (revealer, scan_label, scan_bar),
            stack,
            no_books,
            content,
            wide: Cell::new(false),
            search_timer: RefCell::default(),
        });
        me.connect(&bin);
        me.reload();
        me
    }

    fn connect(self: &Rc<Self>, bin: &adw::BreakpointBin) {
        for (toggles, key, default) in [(&self.view_toggle, "view", "grid"), (&self.filters, "filter", "all")] {
            toggles.set_active_name(Some(&self.app.text(key)));
            let me = self.clone();
            toggles.connect_active_name_notify(move |t| {
                let name = t.active_name();
                me.app.set_setting(key, json!(name.as_deref().unwrap_or(default)));
                me.rebuild();
            });
        }
        let actions = gio::SimpleActionGroup::new();
        for key in ["sort", "group"] {
            let state = self.app.text(key).to_variant();
            let action = gio::SimpleAction::new_stateful(key, Some(glib::VariantTy::STRING), &state);
            let me = self.clone();
            action.connect_change_state(move |a, v| {
                if let Some(v) = v {
                    a.set_state(v);
                    me.app.set_setting(key, json!(v.str().unwrap_or("")));
                    me.rebuild();
                }
            });
            actions.add_action(&action);
        }
        self.page.insert_action_group("library", Some(&actions));
        if let Ok(condition) = adw::BreakpointCondition::parse("min-width: 1100sp") {
            // maximized or full screen: larger covers, Continue Listening side by side
            let wide = adw::Breakpoint::new(condition);
            let me = self.clone();
            wide.connect_apply(move |_| me.set_wide(true));
            let me = self.clone();
            wide.connect_unapply(move |_| me.set_wide(false));
            bin.add_breakpoint(wide);
        }
        let me = self.clone();
        self.search.connect_search_changed(move |_| {
            if let Some(id) = me.search_timer.take() {
                id.remove();
            }
            let m = me.clone();
            let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
                m.search_timer.take();
                m.rebuild();
            });
            me.search_timer.replace(Some(id));
        });
        let me = self.clone();
        self.page.connect_map(move |_| me.sync_progress());
        let me = self.clone();
        self.app.events.connect(move |e| match e {
            Event::Library | Event::BookUpdated(_) => me.reload(),
            Event::ScanStarted => me.on_scan_started(),
            Event::ScanProgress(done, total) => {
                me.scan.2.set_fraction(if *total > 0 { *done as f64 / *total as f64 } else { 0.0 });
                me.scan.1.set_label(&format!("Scanning library… {done} of {total}"));
            }
            Event::ScanFinished(_) => me.scan.0.set_reveal_child(false),
            Event::State => me.update_loaded(0.0),
            Event::Position(_) if on_screen(&me.page) => me.update_loaded(5.0),
            Event::Sleep => me.sync_title(),
            _ => {}
        });
    }

    fn on_scan_started(&self) {
        self.scan.2.set_fraction(0.0);
        self.scan.1.set_label("Scanning library…");
        self.scan.0.set_reveal_child(true);
        if self.books.borrow().is_empty() {
            self.stack.set_visible_child_name("loading");
        }
    }

    pub fn focus_search(&self) {
        self.search_button.set_active(true);
        self.search.grab_focus();
    }

    /// As narrow as a phone. A running timer then needs the room of the title.
    pub fn set_compact(&self, compact: bool) {
        self.timer.set_compact(compact);
        self.sync_title();
        self.rebuild();
    }

    fn sync_title(&self) {
        self.title.set_visible(!(self.timer.is_compact() && self.app.sleep.active()));
    }

    fn set_wide(&self, wide: bool) {
        if self.wide.replace(wide) != wide {
            self.rebuild();
        }
    }

    /// Catch up after being hidden.
    pub fn sync_progress(&self) {
        self.update_loaded(5.0);
    }

    /// Show the place in the loaded book if it moved by more than `step` seconds.
    fn update_loaded(&self, step: f64) {
        let Some(loaded) = self.app.player.book() else { return };
        let pos = self.app.player.position();
        let mut books = self.books.borrow_mut();
        let Some(b) = books.iter_mut().find(|b| b.id == loaded.id) else { return };
        if step == 0.0 || (b.position - pos).abs() > step {
            b.position = pos;
            for v in self.views.borrow().get(&b.id).into_iter().flatten() {
                v.update(&self.app, b);
            }
        }
    }

    pub fn reload(&self) {
        let books = self.app.books();
        let sizes = [0, TILE_SIZES[0], TILE_SIZES[1]];
        let live: std::collections::HashSet<Key> =
            books.iter().flat_map(|b| sizes.iter().map(move |s| Self::key(b, *s))).collect();
        self.cache.borrow_mut().retain(|k, _| live.contains(k));
        self.books.replace(books);
        self.rebuild();
    }

    fn key(b: &Book, size: i32) -> Key {
        let texts = [&b.title, &b.author, &b.narrator, &b.series, &b.series_index].map(Clone::clone);
        let [t, a, n, s, i] = texts;
        let cover = b.cover_path.clone().unwrap_or_default();
        (size, b.id, version(&cover), [t, a, n, s, i, cover])
    }

    /// The same tile or row as before if the book looks the same: searching makes nothing new.
    fn view_of(&self, b: &Book, list: bool) -> View {
        let size = if list { 0 } else { TILE_SIZES[usize::from(self.wide.get())] };
        let make = || if list { View::row(b) } else { View::tile(b, size) };
        let view = self.cache.borrow_mut().entry(Self::key(b, size)).or_insert_with(make).clone();
        view.detach();
        self.note(b, view.clone());
        view
    }

    fn note(&self, b: &Book, view: View) {
        view.update(&self.app, b);
        self.views.borrow_mut().entry(b.id).or_default().push(view);
    }

    pub fn rebuild(&self) {
        self.views.borrow_mut().clear();
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        let books = self.books.borrow();
        self.title.set_subtitle(&match books.len() {
            0 => String::new(),
            1 => "1 book".into(),
            n => format!("{n} books"),
        });
        self.strip.set_visible(!books.is_empty());
        if books.is_empty() {
            self.show_empty();
            return;
        }
        let (filter, query) = (self.app.text("filter"), self.search.text());
        let visible = shelf::visible(&books, &filter, &query, &self.app.text("sort"));
        if filter == "all" && strip(&query).is_empty() {
            self.add_continue(&books);
        }
        if visible.is_empty() {
            self.stack.set_visible_child_name("nomatch");
            return;
        }
        self.stack.set_visible_child_name("library");
        let list = self.app.text("view") == "list";
        for (title, books) in shelf::grouped(visible, &self.app.text("group")) {
            let section = column(12);
            let heading = |text: &str| {
                let l = label(&["title-4"]);
                l.set_label(text);
                l
            };
            if let Some(title) = title {
                let head = gtk::Box::builder().spacing(8).build();
                head.append(&heading(&title));
                let count = gtk::Label::builder().label(books.len().to_string()).valign(gtk::Align::Center);
                head.append(&count.css_classes(["dim-label", "caption", "count-badge"]).build());
                section.append(&head);
            } else if self.content.first_child().is_some() {
                section.append(&heading("All Books"));
            }
            section.append(&self.build_books(&books, list));
            if list {
                // the list has a largest width; its headings line up with it
                self.content.append(&adw::Clamp::builder().maximum_size(1000).child(&section).build());
            } else {
                self.content.append(&section);
            }
        }
    }

    fn show_empty(&self) {
        let folders = self.app.folders();
        self.stack.set_visible_child_name(if folders.is_empty() {
            "empty"
        } else if self.app.scanning() {
            "loading"
        } else {
            let home = home().to_string_lossy().into_owned();
            let places: Vec<String> = folders.iter().map(|f| f.replacen(&home, "~", 1)).collect();
            self.no_books.set_description(Some(&glib::markup_escape_text(&format!(
                "Put .m4b, .mp3, .opus, .flac or .ogg books (or folders of them) into {}. Lectern adds them automatically.",
                places.join(", ")
            ))));
            "nobooks"
        });
    }

    fn opener(&self, ids: Vec<i64>) -> impl Fn(i32) + 'static {
        let (app, open) = (self.app.clone(), self.open.clone());
        move |i| {
            if let Some(b) = ids.get(i as usize).and_then(|id| app.book(*id)) {
                open(&b);
            }
        }
    }

    fn build_books(&self, books: &[&Book], list: bool) -> gtk::Widget {
        let opener = self.opener(books.iter().map(|b| b.id).collect());
        if list {
            let rows = boxed_list();
            for b in books {
                if let View::Row { root, .. } = self.view_of(b, true) {
                    rows.append(&root);
                }
            }
            rows.connect_row_activated(move |_, row| opener(row.index()));
            return rows.upcast();
        }
        let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true);
        let flow = flow.valign(gtk::Align::Start).column_spacing(4).row_spacing(8).css_classes(["books"]);
        let flow = flow.min_children_per_line(2).max_children_per_line(12).activate_on_single_click(true).build();
        for b in books {
            if let View::Tile { root, .. } = self.view_of(b, false) {
                flow.append(&root);
            }
        }
        flow.connect_child_activated(move |_, tile| opener(tile.index()));
        flow.upcast()
    }

    fn add_continue(&self, books: &[Book]) {
        let recent = shelf::in_progress(books);
        let Some((first, others)) = recent.split_first() else { return };
        let section = gtk::Box::builder().spacing(24).build();
        let hero = self.hero(first);
        if self.wide.get() {
            hero.set_width_request(620); // doesn't stretch over a full screen
            hero.set_hexpand(false);
        } else {
            section.set_orientation(gtk::Orientation::Vertical);
        }
        section.append(&hero);
        self.content.append(&section);
        if others.is_empty() {
            return;
        }
        let row = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
        for b in others {
            let content = column(6);
            let cover = CoverImage::new(104, "", None);
            cover.set_book(b);
            content.append(&cover);
            let progress = thin_bar();
            progress.set_width_request(104);
            content.append(&progress);
            let title = ellipsized(&["caption-heading"], &b.title);
            title.set_max_width_chars(1);
            title.set_width_request(104);
            content.append(&title);
            let card = gtk::Button::builder().css_classes(["flat", "small-card"]).child(&content);
            let card = card.tooltip_text(&b.title).build();
            let opener = self.opener(vec![b.id]);
            card.connect_clicked(move |_| opener(0));
            row.append(&card);
            self.note(b, View::Small { progress });
        }
        let scroller = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hexpand(true);
        let scroller = scroller.propagate_natural_height(true).css_classes(["continue-row"]).child(&row).build();
        section.append(&scroller);
    }

    /// The book played last, large.
    fn hero(&self, b: &Book) -> gtk::Box {
        let card = gtk::Box::builder().spacing(18).css_classes(["hero-card"]).build();
        let cover = CoverImage::new(if self.timer.is_compact() { 96 } else { 132 }, "hero", Some(132));
        cover.set_valign(gtk::Align::Center);
        cover.set_book(b);
        card.append(&cover);
        let info = column(4);
        info.set_valign(gtk::Align::Center);
        info.set_hexpand(true);
        info.append(&ellipsized(&["caption-heading", "accent"], "Continue Listening"));
        let title = ellipsized(&["title-2"], &b.title);
        title.set_wrap(true);
        title.set_lines(2);
        info.append(&title);
        if !b.author.is_empty() {
            info.append(&ellipsized(&["dim-label"], &b.author));
        }
        if let Some(i) = b.chapter_index(b.position).filter(|_| b.chapters.len() > 1) {
            let chapter = ellipsized(&["caption", "dim-label"], &b.chapters[i].title);
            chapter.set_margin_top(4);
            info.append(&chapter);
        }
        let progress = thin_bar();
        progress.set_margin_top(8);
        info.append(&progress);
        let left = label(&["caption", "dim-label", "numeric"]);
        info.append(&left);
        card.append(&info);
        let play = gtk::Button::builder().valign(gtk::Align::Center).tooltip_text("Resume");
        let play = play.css_classes(["circular", "suggested-action", "hero-play"]).build();
        let (app, book) = (self.app.clone(), b.clone());
        play.connect_clicked(move |_| {
            if app.player.playing() && app.player.is_loaded(book.id) {
                app.player.pause();
            } else {
                app.play_book(&book, None, true);
            }
        });
        card.append(&play);
        let opener = self.opener(vec![b.id]);
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| opener(0));
        card.add_controller(click);
        self.note(b, View::Hero { progress, left, play });
        card
    }
}
