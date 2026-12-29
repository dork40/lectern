//! The list of bookmarks, on the book page and in Now Playing, and the dialog for a note.
use crate::app::Lectern;
use crate::events::Event;
use adw::prelude::*;
use gtk::glib;
use lectern_core::models::Book;
use lectern_core::text::{format_time, strip};
use std::cell::RefCell;
use std::rc::Rc;

pub fn edit_note(app: &Rc<Lectern>, parent: &impl IsA<gtk::Widget>, bookmark: i64, note: &str) {
    let dialog = adw::AlertDialog::new(Some("Bookmark Note"), None);
    let entry =
        gtk::Entry::builder().text(note).placeholder_text("What happened here?").activates_default(true).build();
    dialog.set_extra_child(Some(&entry));
    dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    let app = app.clone();
    dialog.connect_response(Some("save"), move |_, _| {
        if let Err(e) = app.db.update_bookmark(bookmark, strip(&entry.text())) {
            log::error!("cannot save a note: {e}");
            app.toast("The note could not be saved");
        }
        // which book it belongs to doesn't matter to the lists
        app.events.emit(&Event::Bookmarks(-1));
    });
    dialog.present(Some(parent));
}

pub struct BookmarkList {
    pub list: gtk::ListBox,
    app: Rc<Lectern>,
    book: RefCell<Rc<Book>>,
    places: RefCell<Vec<f64>>,
}

impl BookmarkList {
    pub fn new(app: &Rc<Lectern>, book: Rc<Book>, compact: bool, on_jump: impl Fn() + 'static) -> Rc<Self> {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None);
        let list = list.css_classes([if compact { "navigation-sidebar" } else { "boxed-list" }]).build();
        let me = Rc::new(Self { list, app: app.clone(), book: RefCell::new(book), places: RefCell::default() });
        let m = Rc::downgrade(&me);
        me.list.connect_row_activated(move |_, row| {
            let Some(me) = m.upgrade() else { return };
            let Some(pos) = me.places.borrow().get(row.index() as usize).copied() else { return };
            let book = me.book.borrow().clone();
            if me.app.player.is_loaded(book.id) {
                me.app.jump_to(pos, "bookmark");
                me.app.player.play();
            } else {
                me.app.play_book(&book, Some(pos), true);
            }
            on_jump();
        });
        me.refill();
        me
    }

    pub fn set_book(&self, book: Rc<Book>) {
        self.book.replace(book);
        self.refill();
    }

    pub fn refill(&self) {
        self.list.remove_all();
        let book = self.book.borrow().clone();
        let marks = self.app.db.bookmarks(book.id).unwrap_or_else(|e| {
            log::error!("cannot read the bookmarks: {e}");
            vec![]
        });
        self.places.replace(marks.iter().map(|m| m.position).collect());
        for m in &marks {
            let chapter = book.chapter_index(m.position).map_or("", |i| book.chapters[i].title.as_str());
            let title = [m.note.as_str(), chapter, "Bookmark"].into_iter().find(|t| !t.is_empty()).unwrap_or("");
            let mut under = format_time(m.position, book.duration >= 3600.0);
            if !m.note.is_empty() && !chapter.is_empty() {
                under += &format!(" · {chapter}");
            }
            let row = adw::ActionRow::builder().activatable(true).title(glib::markup_escape_text(title));
            let row = row.subtitle(glib::markup_escape_text(&under)).build();
            row.add_prefix(
                &gtk::Image::builder().icon_name("lectern-bookmarks-symbolic").css_classes(["accent"]).build(),
            );
            let button = |icon: &str, tip: &str| {
                let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]);
                let b = b.valign(gtk::Align::Center).build();
                row.add_suffix(&b);
                b
            };
            let (app, id, note) = (self.app.clone(), m.id, m.note.clone());
            button("lectern-edit-symbolic", "Edit Note").connect_clicked(move |b| {
                if let Some(root) = b.root() {
                    edit_note(&app, &root, id, &note);
                }
            });
            let (app, id, book) = (self.app.clone(), m.id, book.id);
            button("user-trash-symbolic", "Delete Bookmark").connect_clicked(move |_| {
                if let Err(e) = app.db.delete_bookmark(id) {
                    log::error!("cannot delete a bookmark: {e}");
                }
                app.events.emit(&Event::Bookmarks(book));
            });
            self.list.append(&row);
        }
        if marks.is_empty() {
            let row = adw::ActionRow::builder().title("No bookmarks yet").subtitle("Press Ctrl+D while listening");
            self.list.append(&row.activatable(false).sensitive(false).build());
        }
    }
}
