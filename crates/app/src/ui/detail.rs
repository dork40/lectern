//! The page of one book: cover, details, progress, chapters and bookmarks.
use crate::app::Lectern;
use crate::events::Event;
use crate::ui::bookmarks::BookmarkList;
use crate::ui::cover::CoverImage;
use crate::ui::widgets::{TimerIndicator, boxed_list, label, move_bar, on_screen, thin_bar};
use crate::ui::window::book_action;
use adw::prelude::*;
use gtk::{gio, glib};
use lectern_core::models::{Book, Chapter, Kind};
use lectern_core::text::{format_duration, format_time};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Row {
    row: adw::ActionRow,
    number: gtk::Label,
    indicator: gtk::Image,
}

pub struct BookPage {
    pub page: adw::NavigationPage,
    app: Rc<Lectern>,
    book: RefCell<Rc<Book>>,
    cover: CoverImage,
    series: gtk::Label,
    title: gtk::Label,
    author: gtk::Label,
    narrator: gtk::Label,
    meta: gtk::Label,
    progress: gtk::ProgressBar,
    left: gtk::Label,
    pub play: gtk::Button,
    chapters: adw::PreferencesGroup,
    pub chapter_list: gtk::ListBox,
    rows: RefCell<Vec<Row>>,
    shown: RefCell<Vec<Chapter>>,
    pub bookmarks: Rc<BookmarkList>,
    menu: gio::Menu,
    handlers: Cell<[u64; 2]>,
}

pub fn tag(id: i64) -> String {
    format!("book-{id}")
}

impl BookPage {
    pub fn new(app: &Rc<Lectern>, book: Book) -> Rc<Self> {
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&gtk::Label::builder().css_classes(["title"]).build()));
        let menu = gio::Menu::new();
        let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Book Menu");
        header.pack_end(&button.menu_model(&menu).build());
        let timer = TimerIndicator::new(app);
        header.pack_end(&timer.stack);
        toolbar.add_top_bar(&header);

        let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(30);
        let outer = outer.margin_top(18).margin_bottom(36).margin_start(18).margin_end(18).build();
        let clamp = adw::Clamp::builder().maximum_size(860).child(&outer).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true);
        let bin = adw::BreakpointBin::builder().width_request(320).height_request(300);
        let bin = bin.child(&scroller.child(&clamp).build()).build();
        toolbar.set_content(Some(&bin));

        let top = gtk::Box::builder().spacing(30).build();
        let cover = CoverImage::new(240, "large", Some(320));
        top.append(&cover);
        let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true);
        let info = info.valign(gtk::Align::Center).build();
        let wrapped = |css: &[&str]| {
            let l = label(css);
            l.set_wrap(true);
            info.append(&l);
            l
        };
        let series = wrapped(&["caption-heading", "accent"]);
        let title = wrapped(&["title-1"]);
        // can be copied, but takes no focus, or the page would open with the whole title marked
        title.set_selectable(true);
        title.set_focusable(false);
        let author = wrapped(&["title-4"]);
        let narrator = wrapped(&["dim-label"]);
        let meta = wrapped(&["dim-label", "caption", "numeric"]);
        let progress = thin_bar();
        progress.set_margin_top(12);
        info.append(&progress);
        let left = label(&["caption", "dim-label", "numeric"]);
        info.append(&left);
        let buttons = gtk::Box::builder().spacing(12).margin_top(12).build();
        let play = gtk::Button::builder().css_classes(["pill", "suggested-action"]).build();
        buttons.append(&play);
        info.append(&buttons);
        top.append(&info);
        outer.append(&top);

        let chapters = adw::PreferencesGroup::builder().title("Chapters").build();
        let chapter_list = boxed_list();
        chapters.add(&chapter_list);
        outer.append(&chapters);
        let book = Rc::new(book);
        let group = adw::PreferencesGroup::builder().title("Bookmarks").build();
        let bookmarks = BookmarkList::new(app, book.clone(), false, || {});
        group.add(&bookmarks.list);
        outer.append(&group);

        // narrow windows: the cover above the details
        if let Ok(condition) = adw::BreakpointCondition::parse("max-width: 620sp") {
            let narrow = adw::Breakpoint::new(condition);
            narrow.add_setter(&top, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
            narrow.add_setter(&cover, "halign", Some(&gtk::Align::Center.to_value()));
            narrow.add_setter(&buttons, "halign", Some(&gtk::Align::Center.to_value()));
            for l in [&series, &title, &author, &narrator, &meta, &left] {
                narrow.add_setter(l, "xalign", Some(&0.5f32.to_value()));
                narrow.add_setter(l, "justify", Some(&gtk::Justification::Center.to_value()));
            }
            bin.add_breakpoint(narrow);
        }

        let page = adw::NavigationPage::builder().title(&book.title).tag(tag(book.id)).child(&toolbar).build();
        let me = Rc::new(Self {
            page,
            app: app.clone(),
            book: RefCell::new(book),
            cover,
            series,
            title,
            author,
            narrator,
            meta,
            progress,
            left,
            play,
            chapters,
            chapter_list,
            rows: RefCell::default(),
            shown: RefCell::default(),
            bookmarks,
            menu,
            handlers: Cell::default(),
        });
        let m = Rc::downgrade(&me);
        me.play.connect_clicked(move |_| {
            if let Some(me) = m.upgrade() {
                me.on_play();
            }
        });
        let m = Rc::downgrade(&me);
        me.chapter_list.connect_row_activated(move |_, row| {
            if let Some(me) = m.upgrade() {
                me.on_chapter(row.index() as usize);
            }
        });
        let m = Rc::downgrade(&me);
        me.page.connect_map(move |_| {
            if let Some(me) = m.upgrade() {
                me.sync_progress();
            }
        });
        let m = Rc::downgrade(&me);
        let handler = app.events.connect(move |e| {
            if let Some(me) = m.upgrade() {
                me.on_event(e);
            }
        });
        me.handlers.set([handler, timer.handler]);
        me.fill();
        me
    }

    /// The page was left: stop listening.
    pub fn close(&self) {
        self.handlers.get().into_iter().for_each(|h| self.app.events.disconnect(h));
    }

    fn on_event(&self, e: &Event) {
        let id = self.book.borrow().id;
        match e {
            Event::State | Event::Chapter => self.sync_playing(),
            Event::Position(_) if self.app.player.is_loaded(id) && on_screen(&self.page) => self.sync_progress(),
            Event::BookUpdated(i) if *i == id => self.reload(true),
            Event::Library => self.reload(false),
            Event::Bookmarks(i) if *i == id || *i < 0 => self.bookmarks.refill(),
            _ => {}
        }
    }

    /// After a scan the chapters or the cover may be others.
    fn reload(&self, always: bool) {
        let id = self.book.borrow().id;
        let Some(fresh) = self.app.book(id) else { return };
        let changed = always || fresh.chapters != *self.shown.borrow();
        if changed {
            self.book.replace(Rc::new(fresh));
            self.fill();
        } else {
            self.cover.set_book(&fresh);
            let book = Book { cover_path: fresh.cover_path, ..Book::clone(&self.book.borrow()) };
            self.book.replace(Rc::new(book));
        }
    }

    fn fill(&self) {
        let b = self.book.borrow().clone();
        self.page.set_title(&b.title);
        self.cover.set_book(&b);
        let show = |l: &gtk::Label, text: &str| {
            l.set_label(text);
            l.set_visible(!text.is_empty());
        };
        show(&self.title, &b.title);
        show(&self.author, if b.author.is_empty() { "Unknown author" } else { &b.author });
        show(
            &self.narrator,
            &if b.narrator.is_empty() { String::new() } else { format!("Narrated by {}", b.narrator) },
        );
        let number = if b.series_index.is_empty() { String::new() } else { format!(" · Book {}", b.series_index) };
        show(&self.series, &if b.series.is_empty() { String::new() } else { format!("{}{number}", b.series) });
        let mut meta = vec![format_duration(b.duration)];
        if b.chapters.len() > 1 {
            meta.push(format!("{} chapters", b.chapters.len()));
        }
        if !b.year.is_empty() {
            meta.push(b.year.clone());
        }
        if b.kind == Kind::Folder {
            meta.push(format!("{} files", b.tracks.len()));
        }
        show(&self.meta, &meta.join(" · "));

        self.chapter_list.remove_all();
        let rows = b.chapters.iter().enumerate().map(|(i, c)| {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&c.title)).activatable(true).build();
            let number = gtk::Label::builder().label((i + 1).to_string()).css_classes(["dim-label", "numeric"]);
            let number = number.width_chars(3).build();
            row.add_prefix(&number);
            let indicator = gtk::Image::builder().icon_name("media-playback-start-symbolic").css_classes(["accent"]);
            let indicator = indicator.visible(false).width_request(30).build();
            row.add_prefix(&indicator);
            let length = gtk::Label::builder().label(format_time(c.duration(), false));
            row.add_suffix(&length.css_classes(["dim-label", "numeric"]).build());
            self.chapter_list.append(&row);
            Row { row, number, indicator }
        });
        let rows = rows.collect();
        self.rows.replace(rows);
        self.shown.replace(b.chapters.clone());
        self.chapters.set_visible(b.chapters.len() > 1);
        self.bookmarks.set_book(b.clone());
        self.fill_menu(&b);
        self.sync_playing();
    }

    fn fill_menu(&self, b: &Book) {
        self.menu.remove_all();
        let section = gio::Menu::new();
        section.append(Some("Edit Details…"), Some(&book_action("edit-book", b.id)));
        section.append(Some("Find Cover Online…"), Some(&book_action("find-cover", b.id)));
        section.append(Some("Set Cover From File…"), Some(&book_action("cover-from-file", b.id)));
        section.append(Some("Embed Cover Into Files…"), Some(&book_action("embed-cover", b.id)));
        self.menu.append_section(None, &section);
        let section = gio::Menu::new();
        let finished = if b.finished { "Mark as Unfinished" } else { "Mark as Finished" };
        section.append(Some(finished), Some(&book_action("toggle-finished", b.id)));
        section.append(Some("Reset Progress"), Some(&book_action("reset-progress", b.id)));
        section.append(Some("Open Containing Folder"), Some(&book_action("open-folder", b.id)));
        self.menu.append_section(None, &section);
    }

    /// The book with its place of right now, if it is the one loaded.
    fn current(&self) -> (Rc<Book>, bool) {
        let id = self.book.borrow().id;
        let loaded = self.app.player.is_loaded(id);
        if loaded {
            Rc::make_mut(&mut self.book.borrow_mut()).position = self.app.player.position();
        }
        (self.book.borrow().clone(), loaded)
    }

    fn sync_playing(&self) {
        let (b, loaded) = self.current();
        self.play.set_label(if loaded && self.app.player.playing() {
            "Pause"
        } else if b.finished {
            "Listen Again"
        } else if b.position > 1.0 {
            "Resume"
        } else {
            "Play"
        });
        self.progress.set_visible(b.position > 1.0 || b.finished);
        self.sync_progress();
        let now = if loaded || b.position > 1.0 { b.chapter_index(b.position) } else { None };
        for (i, r) in self.rows.borrow().iter().enumerate() {
            let active = Some(i) == now;
            r.indicator.set_visible(active);
            r.number.set_visible(!active);
            if active {
                r.row.add_css_class("current-chapter");
            } else {
                r.row.remove_css_class("current-chapter");
            }
        }
    }

    pub fn sync_progress(&self) {
        let (b, _) = self.current();
        move_bar(&self.progress, b.progress());
        let left = b.time_left_text();
        if self.left.label() != left {
            self.left.set_label(&left);
        }
    }

    fn on_play(&self) {
        let (b, loaded) = self.current();
        if loaded { self.app.player.toggle() } else { self.app.play_book(&b, None, true) }
    }

    fn on_chapter(&self, i: usize) {
        let (b, loaded) = self.current();
        let Some(c) = b.chapters.get(i) else { return };
        if loaded {
            self.app.jump_to(c.start, &c.title);
            self.app.player.play();
        } else {
            self.app.play_book(&b, Some(c.start), true);
        }
    }
}
