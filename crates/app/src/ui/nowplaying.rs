//! The full player page over a blurred cover, and the small player at the bottom of the library.
use crate::app::Lectern;
use crate::events::Event;
use crate::ui::bookmarks::BookmarkList;
use crate::ui::cover::{self, CoverImage};
use crate::ui::widgets::{
    SkipButton, TimerIndicator, audio_button, cast_button, label, move_bar, on_screen, play_icon, set_icon,
    speed_button, thin_bar, visible_step,
};
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango};
use lectern_core::color::{self, Rgb};
use lectern_core::models::Chapter;
use lectern_core::text::{format_duration, format_time};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Background {
        pub path: RefCell<Option<String>>,
        pub version: Cell<u64>,
        pub texture: RefCell<Option<gdk::Texture>>,
        pub color: Cell<Option<Rgb>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Background {
        const NAME: &'static str = "LecternBackground";
        type Type = super::Background;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Background {}

    impl WidgetImpl for Background {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (w, h) = (self.obj().width() as f32, self.obj().height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let dark = adw::StyleManager::default().is_dark();
            let rect = graphene::Rect::new(0.0, 0.0, w, h);
            snapshot.push_clip(&rect);
            let texture = self.texture.borrow();
            if let Some(t) = texture.as_ref() {
                let (tw, th) = (t.width() as f32, t.height() as f32);
                let scale = (w / tw).max(h / th) * 1.35;
                let (dw, dh) = (tw * scale, th * scale);
                snapshot.push_blur(f64::from(w.min(h) * 0.12 + 30.0));
                snapshot.append_texture(t, &graphene::Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh));
                snapshot.pop();
            }
            let plain = if dark { (0.12, 0.12, 0.14) } else { (0.94, 0.94, 0.95) };
            let (r, g, b) = self.color.get().map_or(plain, |c| color::tint(c, dark));
            let alpha = if texture.is_some() { 0.72 } else { 1.0 };
            snapshot.append_color(&gdk::RGBA::new(r as f32, g as f32, b as f32, alpha), &rect);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    /// The cover, very blurred, under a tint of its own colour.
    pub struct Background(ObjectSubclass<imp::Background>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Background {
    fn new() -> Self {
        let me: Self = glib::Object::builder().build();
        me.set_hexpand(true);
        me.set_vexpand(true);
        me.set_can_target(false);
        let weak = me.downgrade();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(me) = weak.upgrade() {
                me.queue_draw();
            }
        });
        me
    }

    fn set_cover(&self, path: Option<&str>) {
        let path = path.filter(|p| !p.is_empty()).map(str::to_string);
        let version = path.as_deref().map_or(0, cover::version);
        let same = self.imp().version.replace(version) == version;
        if same && *self.imp().path.borrow() == path && self.imp().texture.borrow().is_some() {
            return;
        }
        self.imp().path.replace(path.clone());
        self.imp().texture.replace(None);
        self.imp().color.set(path.as_deref().and_then(cover::color_of));
        self.queue_draw();
        let Some(path) = path else { return };
        let weak = self.downgrade();
        cover::load(&path.clone(), 96, move |texture| {
            if let Some(me) = weak.upgrade()
                && me.imp().path.borrow().as_deref() == Some(path.as_str())
            {
                me.imp().texture.replace(texture);
                me.imp().color.set(cover::color_of(&path));
                me.queue_draw();
            }
        });
    }
}

/// A popover with a scrolling list. The width is that of the frame: `min_content_width` doesn't count without a
/// horizontal scrollbar.
fn list_popover(width: i32) -> (gtk::Popover, gtk::ScrolledWindow) {
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never);
    let scroller = scroller.propagate_natural_height(true).max_content_height(420).width_request(width).build();
    (gtk::Popover::builder().child(&scroller).build(), scroller)
}

fn round_button(icon: &str, tip: &str, css: &[&str]) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center);
    // even an empty list takes away the class GTK gives buttons with an icon
    if css.is_empty() { b.build() } else { b.css_classes(css.to_vec()).build() }
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Normal,
    /// As wide as a phone.
    Narrow,
    /// No room for a cover above, so it goes beside the controls.
    Low,
}

pub struct NowPlaying {
    pub root: adw::BreakpointBin,
    app: Rc<Lectern>,
    background: Background,
    pub cover: CoverImage,
    outer: gtk::Box,
    clamp: adw::Clamp,
    timer: TimerIndicator,
    title: gtk::Label,
    author: gtk::Label,
    chapter_label: gtk::Label,
    casting: gtk::Label,
    audio: gtk::MenuButton,
    pub scale: gtk::Scale,
    pub elapsed: gtk::Label,
    remaining: gtk::Label,
    book_left: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    pub play: gtk::Button,
    skips: [SkipButton; 4],
    chapters_button: gtk::MenuButton,
    chapters: (gtk::Popover, gtk::ScrolledWindow),
    bookmarks: (gtk::Popover, gtk::ScrolledWindow),
    chapter: RefCell<Option<Chapter>>,
    /// Set while the slider is dragged; the jump follows shortly after the last move.
    scrub: RefCell<Option<glib::SourceId>>,
}

impl NowPlaying {
    /// `close` goes back to the library, `details` to the page of the book.
    pub fn new(app: &Rc<Lectern>, close: impl Fn() + 'static, details: impl Fn() + 'static) -> Rc<Self> {
        let background = Background::new();
        let overlay = gtk::Overlay::builder().child(&background).build();
        let toolbar = adw::ToolbarView::builder().css_classes(["nowplaying"]).build();
        let header = adw::HeaderBar::builder().show_title(false).build();
        let button = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).build();
        let b = button("go-down-symbolic", "Back to Library");
        b.connect_clicked(move |_| close());
        header.pack_start(&b);
        let b = button("lectern-details-symbolic", "Book Details & Chapters");
        b.connect_clicked(move |_| details());
        header.pack_end(&b);
        if app.screen.available() {
            let b = button("lectern-screen-off-symbolic", "Turn Off Screen and Keyboard Light (Ctrl+B)");
            b.set_action_name(Some("app.screen-off"));
            header.pack_end(&b);
        }
        let timer = TimerIndicator::new(app);
        header.pack_end(&timer.stack);
        header.pack_end(&cast_button(app));
        toolbar.add_top_bar(&header);

        let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(28);
        let outer = outer.valign(gtk::Align::Center).margin_start(24).margin_end(24).margin_bottom(24).build();
        // the cover gives up its room first, so the controls stay in view
        let cover = CoverImage::new(300, "large", Some(460)).shrinkable(96);
        outer.append(&cover);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true);
        let body = body.valign(gtk::Align::Center).build();
        outer.append(&body);
        let centered = |css: &str| {
            let l = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes([css]).build();
            body.append(&l);
            l
        };
        let title = centered("np-title");
        let author = centered("np-author");
        let casting = gtk::Label::builder().css_classes(["accent", "caption-heading"]).margin_top(6);
        let casting = casting.visible(false).build();
        body.append(&casting);
        let chapter_label = centered("np-chapter");
        chapter_label.set_margin_top(10);
        for l in [&title, &chapter_label] {
            l.set_lines(2);
            l.set_ellipsize(pango::EllipsizeMode::End);
        }

        let progress = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).margin_top(18).build();
        let scale = gtk::Scale::builder().draw_value(false).css_classes(["np-scale"]);
        let scale = scale.adjustment(&gtk::Adjustment::new(0.0, 0.0, 1.0, 5.0, 30.0, 0.0)).build();
        progress.append(&scale);
        let times = gtk::Box::builder().margin_start(10).margin_end(10).build();
        let elapsed = label(&["numeric", "caption", "dim-label"]);
        elapsed.set_hexpand(true);
        let remaining = label(&["numeric", "caption", "dim-label"]);
        remaining.set_xalign(1.0);
        times.append(&elapsed);
        times.append(&remaining);
        progress.append(&times);
        let book_left =
            gtk::Label::builder().css_classes(["numeric", "caption", "np-book-left"]).margin_top(6).build();
        progress.append(&book_left);
        body.append(&progress);

        let row = |spacing: i32, top: i32| {
            let b = gtk::Box::builder().spacing(spacing).halign(gtk::Align::Center).margin_top(top).build();
            body.append(&b);
            b
        };
        let controls = row(10, 14);
        let small = ["circular", "flat", "np-small"];
        let previous = round_button("lectern-chapter-prev-symbolic", "Previous Chapter", &small);
        let next = round_button("lectern-chapter-next-symbolic", "Next Chapter", &small);
        let play = round_button(play_icon(false), "Play/Pause (Space)", &["circular", "np-play"]);
        let skips = [
            SkipButton::new(app, false, "np-skip", false),
            SkipButton::new(app, true, "np-skip", false),
            SkipButton::new(app, false, "np-fine", true),
            SkipButton::new(app, true, "np-fine", true),
        ];
        for b in [&previous, &skips[0].button, &play, &skips[1].button, &next] {
            controls.append(b);
        }
        let fine = row(110, 2); // lines up under the big ones
        fine.append(&skips[2].button);
        fine.append(&skips[3].button);
        let extras = row(6, 14);
        extras.append(&speed_button(app));
        let audio = audio_button(app);
        extras.append(&audio);
        let menu = |icon: &str, tip: &str, popover: &gtk::Popover| {
            let b = gtk::MenuButton::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center);
            b.popover(popover).build()
        };
        let (chapters, bookmarks) = (list_popover(320), list_popover(340));
        let chapters_button = menu("view-list-symbolic", "Chapters", &chapters.0);
        extras.append(&chapters_button);
        let add = round_button("lectern-bookmark-add-symbolic", "Add Bookmark (Ctrl+D)", &[]);
        add.set_action_name(Some("app.add-bookmark"));
        extras.append(&add);
        extras.append(&menu("lectern-bookmarks-symbolic", "Bookmarks", &bookmarks.0));

        let clamp = adw::Clamp::builder().maximum_size(520).child(&outer).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp);
        toolbar.set_content(Some(&scroller.propagate_natural_height(true).build()));
        overlay.add_overlay(&toolbar);
        let root = adw::BreakpointBin::builder().width_request(320).height_request(300).child(&overlay).build();

        let me = Rc::new(Self {
            root,
            app: app.clone(),
            background,
            cover,
            outer,
            clamp,
            timer,
            title,
            author,
            chapter_label,
            casting,
            audio,
            scale,
            elapsed,
            remaining,
            book_left,
            previous,
            next,
            play,
            skips,
            chapters_button,
            chapters,
            bookmarks,
            chapter: RefCell::default(),
            scrub: RefCell::default(),
        });
        me.connect();
        me.sync_book();
        me
    }

    fn connect(self: &Rc<Self>) {
        let p = self.app.player.clone();
        self.previous.connect_clicked(move |_| p.previous_chapter());
        let p = self.app.player.clone();
        self.next.connect_clicked(move |_| p.next_chapter());
        let app = self.app.clone();
        self.play.connect_clicked(move |_| app.toggle());
        let me = self.clone();
        self.scale.connect_change_value(move |_, _, value| {
            me.on_scrub(value);
            glib::Propagation::Proceed
        });
        let me = self.clone();
        self.chapters.0.connect_show(move |_| me.fill_chapters());
        let me = self.clone();
        self.bookmarks.0.connect_show(move |_| me.fill_bookmarks());
        let me = self.clone();
        self.root.connect_map(move |_| me.sync_position(me.app.player.position()));
        // small windows shrink the cover, large ones make it grow
        for (size, layout, condition) in [
            (300, Layout::Narrow, "max-width: 450px"),
            (240, Layout::Narrow, "max-width: 400px"),
            (240, Layout::Low, "max-height: 580px and min-width: 600px"),
            (380, Layout::Normal, "min-height: 820px and min-width: 800px"),
            (460, Layout::Normal, "min-height: 980px and min-width: 1000px"),
        ] {
            let Ok(condition) = adw::BreakpointCondition::parse(condition) else { continue };
            let b = adw::Breakpoint::new(condition);
            let me = self.clone();
            b.connect_apply(move |_| me.set_layout(size, layout));
            let me = self.clone();
            b.connect_unapply(move |_| me.set_layout(300, Layout::Normal));
            self.root.add_breakpoint(b);
        }
        let me = self.clone();
        self.app.events.connect(move |e| match e {
            Event::Book => me.sync_book(),
            Event::State => me.sync_state(),
            Event::Position(pos) => me.on_position(*pos),
            Event::Chapter => me.sync_chapter(),
            Event::Casting => me.sync_casting(),
            Event::Rate => me.sync_position(me.app.player.position()),
            Event::Bookmarks(_) if me.bookmarks.0.is_visible() => me.fill_bookmarks(),
            _ => {}
        });
    }

    fn set_layout(&self, size: i32, layout: Layout) {
        let low = layout == Layout::Low;
        self.cover.set_size(size);
        self.cover.set_valign(if low { gtk::Align::Center } else { gtk::Align::Start });
        self.outer.set_orientation(if low { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
        self.outer.set_margin_bottom(if low { 12 } else { 24 });
        self.clamp.set_maximum_size(if low { 760 } else { 520.max(size + 160) });
        self.timer.set_compact(layout == Layout::Narrow);
    }

    pub fn refresh_skips(&self) {
        self.skips.iter().for_each(SkipButton::refresh);
    }

    fn sync_book(&self) {
        let Some(b) = self.app.player.book() else { return };
        self.cover.set_book(&b);
        self.background.set_cover(b.cover_path.as_deref());
        self.title.set_label(&b.title);
        self.author.set_label(&b.author);
        let several = b.chapters.len() > 1;
        self.previous.set_visible(several);
        self.next.set_visible(several);
        self.chapters_button.set_visible(several);
        self.sync_chapter();
        self.sync_state();
    }

    fn sync_casting(&self) {
        let (name, effects) = (self.app.player.cast_name(), self.app.player.cast_supports_effects());
        self.casting.set_visible(name.is_some());
        self.casting.set_label(&name.map_or(String::new(), |n| format!("Playing on {n}")));
        self.audio.set_sensitive(effects);
        let tip = if effects { "Audio Boost & Effects" } else { "Audio effects aren't available on Chromecast" };
        self.audio.set_tooltip_text(Some(tip));
    }

    fn sync_state(&self) {
        set_icon(&self.play, play_icon(self.app.player.playing()));
    }

    fn sync_chapter(&self) {
        let Some(b) = self.app.player.book() else { return };
        let i = self.app.player.chapter_index();
        let chapter = i.and_then(|i| b.chapters.get(i));
        self.chapter_label.set_visible(b.chapters.len() > 1 && chapter.is_some());
        if let (Some(c), Some(i)) = (chapter, i) {
            self.chapter_label.set_label(&format!("{}  ·  {} of {}", c.title, i + 1, b.chapters.len()));
        }
        self.chapter.replace(chapter.filter(|_| b.chapters.len() > 1).cloned());
        self.sync_position(self.app.player.position());
    }

    /// The part of the book the slider shows: the chapter, or everything if there is only one.
    fn bounds(&self) -> (f64, f64) {
        self.chapter.borrow().as_ref().map_or((0.0, self.app.player.duration()), |c| (c.start, c.end))
    }

    fn times(pos: f64, start: f64, end: f64) -> (String, String) {
        let hours = end - start >= 3600.0;
        (format_time(pos - start, hours), format!("-{}", format_time(end - pos, hours)))
    }

    /// Four times a second: draws only when the slider moves by a pixel or a time changes.
    fn on_position(&self, pos: f64) {
        if self.app.player.book().is_none() || self.scrub.borrow().is_some() || !on_screen(&self.root) {
            return;
        }
        let (start, end) = self.bounds();
        let a = self.scale.adjustment();
        let moved = (pos.max(start).min(end) - a.value()).abs() >= (end - start) * visible_step(&self.scale);
        let (elapsed, remaining) = Self::times(pos, start, end);
        if moved
            || (a.lower(), a.upper()) != (start, end)
            || self.elapsed.label() != elapsed
            || self.remaining.label() != remaining
        {
            self.sync_position(pos);
        }
    }

    pub fn sync_position(&self, pos: f64) {
        if self.app.player.book().is_none() || self.scrub.borrow().is_some() || !on_screen(&self.root) {
            return;
        }
        let (start, end) = self.bounds();
        self.scale.adjustment().configure(pos.max(start).min(end), start, end, 5.0, 30.0, 0.0);
        self.show_times(pos, start, end);
    }

    fn show_times(&self, pos: f64, start: f64, end: f64) {
        let (elapsed, remaining) = Self::times(pos, start, end);
        self.elapsed.set_label(&elapsed);
        self.remaining.set_label(&remaining);
        let (length, rate) = (self.app.player.duration(), self.app.player.rate());
        let left = (length - pos).max(0.0);
        let percent = if length > 0.0 { (100.0 * pos / length) as i64 } else { 0 };
        let mut text = format!("{} left in book · {percent}%", format_duration(left));
        if (rate - 1.0).abs() > 0.01 {
            text += &format!(" · {} at {rate}×", format_duration(left / rate));
        }
        self.book_left.set_label(&text);
    }

    fn on_scrub(self: &Rc<Self>, value: f64) {
        let (start, end) = self.bounds();
        let value = value.max(start).min(end);
        self.show_times(value, start, end);
        if let Some(id) = self.scrub.take() {
            id.remove();
        }
        let me = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
            me.scrub.take();
            me.app.jump_to(value, "the new position");
        });
        self.scrub.replace(Some(id));
    }

    fn fill_bookmarks(&self) {
        let Some(b) = self.app.player.book() else { return };
        let popover = self.bookmarks.0.downgrade();
        let marks = BookmarkList::new(&self.app, b, true, move || {
            if let Some(p) = popover.upgrade() {
                p.popdown();
            }
        });
        self.bookmarks.1.set_child(Some(&marks.list));
        // the list lives as long as its widget
        marks.list.clone().connect_destroy(move |_| {
            let _ = &marks;
        });
    }

    fn fill_chapters(&self) {
        let Some(b) = self.app.player.book() else { return };
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let current = self.app.player.chapter_index();
        for c in &b.chapters {
            let line = gtk::Box::builder().spacing(12).margin_start(6).margin_end(6).margin_top(4);
            let line = line.margin_bottom(4).build();
            let title = label(&[]);
            title.set_label(&c.title);
            title.set_hexpand(true);
            title.set_ellipsize(pango::EllipsizeMode::End);
            title.set_max_width_chars(36);
            line.append(&title);
            let length = gtk::Label::builder().label(format_time(c.duration(), false));
            line.append(&length.css_classes(["dim-label", "numeric", "caption"]).build());
            list.append(&gtk::ListBoxRow::builder().child(&line).build());
        }
        let (app, popover) = (self.app.clone(), self.chapters.0.downgrade());
        list.connect_row_activated(move |_, row| {
            if let Some(c) = b.chapters.get(row.index() as usize) {
                app.jump_to(c.start, &c.title);
            }
            if let Some(p) = popover.upgrade() {
                p.popdown();
            }
        });
        self.chapters.1.set_child(Some(&list));
        if let Some(row) = current.and_then(|i| list.row_at_index(i as i32)) {
            list.select_row(Some(&row));
            glib::idle_add_local_once(move || {
                row.grab_focus();
            });
        }
    }
}

/// The bar at the bottom: cover, title and chapter, the main buttons and a thin line for the progress.
pub struct MiniPlayer {
    pub root: gtk::Box,
    app: Rc<Lectern>,
    progress: gtk::ProgressBar,
    cover: CoverImage,
    title: gtk::Label,
    subtitle: gtk::Label,
    play: gtk::Button,
    skips: [SkipButton; 2],
}

impl MiniPlayer {
    pub fn new(app: &Rc<Lectern>) -> Rc<Self> {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["miniplayer"]).build();
        let progress = thin_bar();
        progress.add_css_class("mini-progress");
        root.append(&progress);
        let row =
            gtk::Box::builder().spacing(12).margin_start(12).margin_end(8).margin_top(8).margin_bottom(8).build();
        let cover = CoverImage::new(44, "small", None);
        cover.set_valign(gtk::Align::Center);
        row.append(&cover);
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true);
        let text = text.valign(gtk::Align::Center).build();
        let (title, subtitle) = (label(&["heading"]), label(&["caption", "dim-label"]));
        for l in [&title, &subtitle] {
            l.set_ellipsize(pango::EllipsizeMode::End);
            text.append(l);
        }
        row.append(&text);
        let skips = [SkipButton::new(app, false, "", false), SkipButton::new(app, true, "", false)];
        let play = round_button(play_icon(false), "Play/Pause", &["circular", "mini-play"]);
        for b in [&skips[0].button, &play, &skips[1].button] {
            row.append(b);
        }
        root.append(&row);
        let me = Rc::new(Self { root, app: app.clone(), progress, cover, title, subtitle, play, skips });
        let a = app.clone();
        me.play.connect_clicked(move |_| a.toggle());
        let m = me.clone();
        me.root.connect_map(move |_| m.sync_position(m.app.player.position(), true));
        let m = me.clone();
        app.events.connect(move |e| match e {
            Event::Book | Event::Chapter | Event::Casting => m.sync(),
            Event::State => m.sync_state(),
            Event::Position(pos) => m.sync_position(*pos, false),
            _ => {}
        });
        me.sync();
        me
    }

    pub fn refresh_skips(&self) {
        self.skips.iter().for_each(SkipButton::refresh);
    }

    fn sync(&self) {
        let Some(b) = self.app.player.book() else { return };
        self.cover.set_book(&b);
        self.title.set_label(&b.title);
        let chapter = self.app.player.chapter().filter(|_| b.chapters.len() > 1);
        let text = chapter.as_ref().map_or(&b.author, |c| &c.title);
        match self.app.player.cast_name() {
            Some(name) => self.subtitle.set_label(&format!("On {name} · {text}")),
            None => self.subtitle.set_label(text),
        }
        self.sync_state();
        self.sync_position(self.app.player.position(), true);
    }

    fn sync_state(&self) {
        set_icon(&self.play, play_icon(self.app.player.playing()));
    }

    /// Hidden behind Now Playing nothing is drawn; `always` catches up afterwards.
    pub fn sync_position(&self, pos: f64, always: bool) {
        if always || on_screen(&self.root) {
            let length = self.app.player.duration();
            move_bar(&self.progress, if length > 0.0 { pos / length } else { 0.0 });
        }
    }
}
