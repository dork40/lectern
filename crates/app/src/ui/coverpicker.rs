//! Find Cover: search online, choose one, or take an image file.
use crate::app::Lectern;
use crate::ui::cover::CoverImage;
use crate::ui::widgets::label;
use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use lectern_core::covers;
use lectern_core::coversearch::{self, Error, Found};
use lectern_core::db::now;
use lectern_core::models::Book;
use lectern_core::text::strip;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn tile(f: &Found) -> gtk::FlowBoxChild {
    let content =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["cover-result"]);
    let content = content.build();
    let picture = CoverImage::new(140, "", None);
    picture.set_names(&f.title, &f.author);
    content.append(&picture);
    let line = |text: &str, css: &[&str]| {
        let l = label(css);
        l.set_label(text);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_max_width_chars(1);
        l.set_width_request(140);
        content.append(&l);
    };
    line(&f.title, &["caption-heading"]);
    line(if f.author.is_empty() { "—" } else { &f.author }, &["caption", "dim-label"]);
    let source = label(&["caption", "dim-label"]);
    source.set_label(&format!("{} · {}% match", f.source.name(), (f.score * 100.0) as i64));
    content.append(&source);
    let tip = format!("{}\n{}\n{}", f.title, f.author, f.source.name());
    let (weak, url) = (picture.downgrade(), f.thumb.clone());
    glib::spawn_future_local(async move {
        let work = move || {
            let data = coversearch::fetch_image(&[url], 200).ok()?;
            gdk::Texture::from_bytes(&glib::Bytes::from_owned(data)).ok()
        };
        if let Ok(Some(texture)) = gio::spawn_blocking(work).await
            && let Some(picture) = weak.upgrade()
        {
            picture.set_texture(&texture);
        }
    });
    gtk::FlowBoxChild::builder().child(&content).tooltip_text(tip).build()
}

pub struct CoverPicker {
    pub dialog: adw::Dialog,
    app: Rc<Lectern>,
    book: Book,
    pub entry: gtk::SearchEntry,
    pub apply: gtk::Button,
    pub stack: gtk::Stack,
    pub flow: gtk::FlowBox,
    found: RefCell<Vec<Found>>,
    /// Which search is the latest one.
    round: Cell<u32>,
}

fn both(b: &Book) -> String {
    [&b.title, &b.author].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

impl CoverPicker {
    pub fn new(app: &Rc<Lectern>, book: &Book) -> Rc<Self> {
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
        let cancel = gtk::Button::with_label("Cancel");
        header.pack_start(&cancel);
        let apply =
            gtk::Button::builder().label("Use Cover").css_classes(["suggested-action"]).sensitive(false).build();
        header.pack_end(&apply);
        toolbar.add_top_bar(&header);
        let bar = gtk::Box::builder().spacing(6).margin_start(12).margin_end(12).margin_bottom(6).build();
        let entry = gtk::SearchEntry::builder().hexpand(true).text(both(book)).build();
        bar.append(&entry);
        let file =
            gtk::Button::builder().icon_name("lectern-folder-open-symbolic").tooltip_text("Choose Image File…");
        let file = file.build();
        bar.append(&file);
        toolbar.add_top_bar(&bar);

        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        let wait = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12);
        let wait = wait.valign(gtk::Align::Center).build();
        wait.append(&adw::Spinner::builder().width_request(40).height_request(40).build());
        let text = "Searching iTunes, Open Library and Google Books…";
        wait.append(&gtk::Label::builder().label(text).css_classes(["dim-label"]).build());
        stack.add_named(&wait, Some("loading"));
        let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::Single).homogeneous(true);
        let flow = flow.valign(gtk::Align::Start).halign(gtk::Align::Center).max_children_per_line(6);
        let flow = flow.min_children_per_line(2).column_spacing(12).row_spacing(12).margin_start(12).margin_end(12);
        let flow = flow.margin_top(6).margin_bottom(12).build();
        let scroller = gtk::ScrolledWindow::builder().child(&flow).hscrollbar_policy(gtk::PolicyType::Never).build();
        stack.add_named(&scroller, Some("results"));
        let empty = adw::StatusPage::builder().icon_name("system-search-symbolic").title("No Covers Found");
        let empty = empty.description("Try different search words, or choose an image file.").build();
        stack.add_named(&empty, Some("empty"));
        let offline = adw::StatusPage::builder().icon_name("lectern-offline-symbolic").title("You're Offline");
        let offline = offline.description("Cover search needs an internet connection.").build();
        let retry =
            gtk::Button::builder().label("Try Again").css_classes(["pill"]).halign(gtk::Align::Center).build();
        offline.set_child(Some(&retry));
        stack.add_named(&offline, Some("offline"));
        toolbar.set_content(Some(&stack));
        let dialog =
            adw::Dialog::builder().title("Find Cover").content_width(680).content_height(620).child(&toolbar);
        let me = Rc::new(Self {
            dialog: dialog.build(),
            app: app.clone(),
            book: book.clone(),
            entry,
            apply,
            stack,
            flow,
            found: RefCell::default(),
            round: Cell::new(0),
        });
        // the dialog keeps this alive until it is closed
        let on = |f: fn(&Rc<Self>)| {
            let me = Rc::downgrade(&me);
            move || {
                if let Some(me) = me.upgrade() {
                    f(&me);
                }
            }
        };
        let f = on(|me| {
            me.dialog.close();
        });
        cancel.connect_clicked(move |_| f());
        let f = on(Self::use_selected);
        me.apply.connect_clicked(move |_| f());
        let f = on(Self::use_selected);
        me.flow.connect_child_activated(move |_, _| f());
        let f = on(Self::search);
        me.entry.connect_activate(move |_| f());
        let f = on(Self::search);
        retry.connect_clicked(move |_| f());
        let f = on(|me| {
            let done = me.clone();
            choose_file(&me.app, &me.book, move || {
                done.dialog.close();
            });
        });
        file.connect_clicked(move |_| f());
        let apply = me.apply.clone();
        me.flow.connect_selected_children_changed(move |f| apply.set_sensitive(!f.selected_children().is_empty()));
        let keep = RefCell::new(Some(me.clone()));
        me.dialog.connect_closed(move |_| {
            keep.take();
        });
        me.search();
        me
    }

    pub fn search(self: &Rc<Self>) {
        let query = strip(&self.entry.text()).to_string();
        if query.is_empty() {
            return;
        }
        let round = self.round.get() + 1;
        self.round.set(round);
        self.stack.set_visible_child_name("loading");
        let as_is = query == both(&self.book);
        let (title, author) =
            if as_is { (self.book.title.clone(), self.book.author.clone()) } else { (query, String::new()) };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || coversearch::search(&title, &author)).await;
            if me.round.get() != round {
                return;
            }
            match found {
                Ok(Ok(found)) => me.show(found),
                Ok(Err(Error::Offline(_))) => me.stack.set_visible_child_name("offline"),
                _ => me.stack.set_visible_child_name("empty"),
            }
        });
    }

    fn show(&self, found: Vec<Found>) {
        self.flow.remove_all();
        found.iter().for_each(|f| self.flow.append(&tile(f)));
        self.stack.set_visible_child_name(if found.is_empty() { "empty" } else { "results" });
        self.found.replace(found);
        if let Some(first) = self.flow.child_at_index(0) {
            self.flow.select_child(&first);
        }
    }

    pub fn use_selected(self: &Rc<Self>) {
        let selected = self.flow.selected_children().first().map(|c| c.index() as usize);
        let Some(urls) = selected.and_then(|i| self.found.borrow().get(i).map(|f| f.full.clone())) else { return };
        self.apply.set_sensitive(false);
        self.stack.set_visible_child_name("loading");
        let (me, dirs, id, path) = (self.clone(), self.app.dirs.clone(), self.book.id, self.book.path.clone());
        glib::spawn_future_local(async move {
            let work = move || {
                let data = coversearch::fetch_image(&urls, 2048)?;
                covers::keep(&dirs, id, &path, &data, now() as u64).map_err(|e| Error::Other(e.to_string()))
            };
            match gio::spawn_blocking(work).await.unwrap_or_else(|_| Err(Error::Other(String::new()))) {
                Ok(path) => {
                    me.app.set_cover(me.book.id, &path.to_string_lossy(), "online");
                    me.dialog.close();
                    maybe_offer_embed(&me.app, me.book.id);
                }
                Err(e) => {
                    log::info!("cannot download a cover: {e}");
                    me.apply.set_sensitive(true);
                    me.stack.set_visible_child_name("results");
                    let why = if matches!(e, Error::Offline(_)) { " — you seem to be offline" } else { "" };
                    me.app.toast(&format!("Could not download that cover{why}"));
                }
            }
        });
    }
}

pub fn choose_file(app: &Rc<Lectern>, book: &Book, done: impl Fn() + 'static) {
    let images = gtk::FileFilter::new();
    images.set_name(Some("Images"));
    images.add_mime_type("image/*");
    let filters = gio::ListStore::from_iter([images]);
    let dialog = gtk::FileDialog::builder().title("Choose Cover Image").filters(&filters);
    let dialog = dialog.initial_folder(&gio::File::for_path(book.folder())).build();
    let (app, book) = (app.clone(), book.clone());
    let window = app.window().map(|w| w.window.clone());
    dialog.open(window.as_ref(), gio::Cancellable::NONE, move |file| {
        if let Some(path) = file.ok().and_then(|f| f.path())
            && app.choose_cover(&book, &path)
        {
            done();
            maybe_offer_embed(&app, book.id);
        }
    });
}

pub fn maybe_offer_embed(app: &Rc<Lectern>, id: i64) {
    if app.offers_to_embed()
        && let Some(b) = app.book(id)
    {
        confirm_embed(app, &b);
    }
}

pub fn files(n: usize) -> String {
    format!("{n} audio file{}", if n == 1 { "" } else { "s" })
}

pub fn confirm_embed(app: &Rc<Lectern>, book: &Book) {
    let body = format!(
        "This modifies {} of “{}”. Lectern shows the cover either way.",
        files(book.tracks.len()),
        book.title
    );
    let ask = adw::AlertDialog::new(Some("Embed Cover Into Files?"), Some(&body));
    ask.add_responses(&[("cancel", "Only Use in Lectern"), ("embed", "Embed")]);
    ask.set_response_appearance("embed", adw::ResponseAppearance::Suggested);
    ask.set_default_response(Some("cancel"));
    let (a, book) = (app.clone(), book.clone());
    ask.connect_response(Some("embed"), move |_, _| a.embed_cover(&book));
    ask.present(app.window().map(|w| w.window.clone()).as_ref());
}
