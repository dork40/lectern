//! Sleep timer, preferences and listening statistics.
use crate::app::Lectern;
use crate::ui::cover::CoverImage;
use crate::ui::coverpicker::files as files_text;
use crate::ui::widgets::boxed_list;
use crate::ui::window::MainWindow;
use adw::prelude::*;
use gtk::glib;
use lectern_core::consts::home;
use lectern_core::db::today;
use lectern_core::models::Book;
use lectern_core::text::strip;
use lectern_core::{sleeptimer, stats, themes};
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;

fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    g.set_description(description);
    g
}

/// A switch for a setting.
fn switch(app: &Rc<Lectern>, title: &str, subtitle: &str, key: &'static str) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(app.flag(key)).build();
    let app = app.clone();
    row.connect_active_notify(move |r| app.set_setting(key, json!(r.is_active())));
    row
}

/// A number for a setting. `range`: lowest, highest, step.
fn spin(app: &Rc<Lectern>, title: &str, subtitle: &str, range: (f64, f64, f64), key: &'static str) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(range.0, range.1, range.2);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(app.number(key));
    let app = app.clone();
    row.connect_value_notify(move |r| app.set_setting(key, json!(r.value() as i64)));
    row
}

fn dialog(title: &str, width: i32, page: &adw::PreferencesPage) -> adw::Dialog {
    let view = adw::ToolbarView::builder().content(page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    adw::Dialog::builder().title(title).content_width(width).child(&view).build()
}

const COME_BACK: &str = "They come back when you touch the keyboard or mouse";

pub fn sleep_timer(app: &Rc<Lectern>) -> adw::Dialog {
    let last = app.setting("sleep_last");
    let (mode, minutes) = (last["mode"].as_str(), last["minutes"].as_i64());
    let page = adw::PreferencesPage::new();
    let dialog = dialog("Sleep Timer", 420, &page);

    // what to start: seconds, or None for the end of the chapter
    let start = {
        let (app, dialog) = (app.clone(), dialog.downgrade());
        Rc::new(move |seconds: Option<i64>| {
            match seconds {
                None => {
                    app.sleep.start_end_of_chapter();
                    app.set_setting("sleep_last", json!({"mode": "chapter"}));
                }
                Some(0) => return,
                Some(s) => {
                    app.sleep.start_seconds(s);
                    let mut last = json!({"mode": "duration", "seconds": s});
                    if s % 60 == 0 {
                        last["minutes"] = json!(s / 60); // marks the preset the next time
                    }
                    app.set_setting("sleep_last", last);
                }
            }
            if app.flag("sleep_screen_off") {
                app.screen.turn_off();
            }
            if let Some(d) = dialog.upgrade() {
                d.close();
            }
        })
    };

    let presets = group("Stop Playback In", None);
    let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true);
    let flow = flow.max_children_per_line(3).min_children_per_line(3).column_spacing(8).row_spacing(8).build();
    for m in sleeptimer::PRESETS {
        let b = gtk::Button::builder().label(format!("{m} min")).css_classes(["pill", "timer-preset"]).build();
        if mode == Some("duration") && minutes == Some(m) {
            b.add_css_class("suggested-action");
        }
        let start = start.clone();
        b.connect_clicked(move |_| start(Some(m * 60)));
        flow.append(&b);
    }
    presets.add(&flow);
    let chapter = gtk::Button::builder().label("End of Current Chapter").css_classes(["pill"]).margin_top(8).build();
    if mode == Some("chapter") {
        chapter.add_css_class("suggested-action");
    }
    chapter.set_sensitive(app.player.book().is_some_and(|b| !b.chapters.is_empty()));
    let s = start.clone();
    chapter.connect_clicked(move |_| s(None));
    presets.add(&chapter);
    page.add(&presets);

    let custom = group("Custom", None);
    let total = match mode {
        Some("duration") => last["seconds"].as_i64().unwrap_or(minutes.unwrap_or(30) * 60),
        _ => 1800,
    };
    let rows = [("Hours", 12.0, total / 3600), ("Minutes", 59.0, total / 60 % 60), ("Seconds", 59.0, total % 60)];
    let rows = rows.map(|(title, max, value)| {
        let row = adw::SpinRow::with_range(0.0, max, 1.0);
        row.set_title(title);
        row.set_value(value as f64);
        custom.add(&row);
        row
    });
    let go = adw::ButtonRow::builder().title("Start Custom Timer").css_classes(["suggested-action"]).build();
    let s = start.clone();
    go.connect_activated(move |_| {
        let [h, m, sec] = &rows;
        s(Some(h.value() as i64 * 3600 + m.value() as i64 * 60 + sec.value() as i64));
    });
    custom.add(&go);
    page.add(&custom);

    let end = group("When the Timer Ends", None);
    let fade = switch(app, "Fade Out", "Lower the volume gradually at the end", "sleep_fade");
    let fade_length = spin(app, "Fade Length", "Seconds", (5.0, 300.0, 5.0), "sleep_fade_seconds");
    fade.bind_property("active", &fade_length, "sensitive").sync_create().build();
    let why = "Seconds to go back, so you don't miss what you dozed through";
    let rewind = spin(app, "Rewind on Stop", why, (0.0, 600.0, 5.0), "sleep_rewind_seconds");
    let why = "Go back to where the timer started, to re-hear everything after you dozed off";
    let whole = switch(app, "Rewind the Whole Timer", why, "sleep_rewind_whole");
    whole.bind_property("active", &rewind, "sensitive").sync_create().invert_boolean().build();
    end.add(&fade);
    end.add(&fade_length);
    end.add(&rewind);
    end.add(&whole);
    page.add(&end);
    if app.screen.available() {
        let title = "Turn Off Screen and Keyboard Light";
        end.add(&switch(app, title, COME_BACK, "sleep_end_screen_off"));
        let begin = group("When the Timer Starts", None);
        begin.add(&switch(app, title, COME_BACK, "sleep_screen_off"));
        page.add(&begin);
    }
    if app.sleep.active() {
        let g = adw::PreferencesGroup::new();
        let cancel =
            adw::ButtonRow::builder().title("Cancel Running Timer").css_classes(["destructive-action"]).build();
        let (app, d) = (app.clone(), dialog.downgrade());
        cancel.connect_activated(move |_| {
            app.sleep.cancel();
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        g.add(&cancel);
        page.add(&g);
    }
    dialog
}

// ------------------------------------------------------------------ details
pub fn edit_details(app: &Rc<Lectern>, book: &Book) -> adw::Dialog {
    let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    let cancel = gtk::Button::with_label("Cancel");
    header.pack_start(&cancel);
    let save = gtk::Button::builder().label("Save").css_classes(["suggested-action"]).build();
    header.pack_end(&save);
    let page = adw::PreferencesPage::new();
    let top = adw::PreferencesGroup::new();
    let cover = CoverImage::new(120, "", None);
    cover.set_book(book);
    cover.set_margin_bottom(6);
    top.add(&cover);
    page.add(&top);
    let fields = group("", Some("Changes are stored in Lectern's library and survive rescans."));
    let rows = [
        ("title", "Title"),
        ("author", "Author"),
        ("narrator", "Narrator"),
        ("series", "Series"),
        ("series_index", "Number in Series"),
        ("year", "Year"),
    ]
    .map(|(key, label)| {
        let row = adw::EntryRow::builder().title(label).text(book.field(key)).build();
        fields.add(&row);
        (key, row)
    });
    page.add(&fields);
    let files = adw::PreferencesGroup::new();
    let write = adw::SwitchRow::builder().title("Also Write to Audio Files");
    let write = write.subtitle("Update the tags inside the files as well").build();
    files.add(&write);
    page.add(&files);
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&header);
    let dialog = adw::Dialog::builder().title("Edit Details").content_width(460).child(&view).build();
    let d = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    let (app, book, d) = (app.clone(), book.clone(), dialog.downgrade());
    save.connect_clicked(move |_| {
        let new = || rows.iter().map(|(key, row)| (*key, strip(&row.text()).to_string()));
        if write.is_active() {
            let body = format!("This modifies {}.", files_text(book.tracks.len()));
            let ask = adw::AlertDialog::new(Some("Write Tags to Files?"), Some(&body));
            ask.add_responses(&[("cancel", "Cancel"), ("write", "Write Tags")]);
            ask.set_response_appearance("write", adw::ResponseAppearance::Suggested);
            let (app, book, dialog, all) = (app.clone(), book.clone(), d.clone(), new().collect::<Vec<_>>());
            ask.connect_response(Some("write"), move |_, _| {
                app.edit_details(&book, all.clone());
                app.write_details(&book, all.clone());
                if let Some(d) = dialog.upgrade() {
                    d.close();
                }
            });
            ask.present(d.upgrade().as_ref());
            return;
        }
        let changed: Vec<_> = new().filter(|(key, text)| text != book.field(key)).collect();
        if !changed.is_empty() {
            app.edit_details(&book, changed);
        }
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    dialog
}

// -------------------------------------------------------------- preferences
struct Folders {
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<gtk::Widget>>,
    app: Rc<Lectern>,
    window: std::rc::Weak<MainWindow>,
}

impl Folders {
    fn fill(self: &Rc<Self>) {
        for row in self.rows.take() {
            self.group.remove(&row);
        }
        let home = home().to_string_lossy().into_owned();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        for path in self.app.folders() {
            let title = glib::markup_escape_text(&path.replacen(&home, "~", 1));
            let row = adw::ActionRow::builder().title(title).build();
            row.add_prefix(&gtk::Image::from_icon_name("folder-symbolic"));
            let remove = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center);
            let remove = remove.css_classes(["flat"]).tooltip_text("Remove From Library").build();
            let me = self.clone();
            remove.connect_clicked(move |_| me.ask_to_remove(&path));
            row.add_suffix(&remove);
            rows.push(row.upcast());
        }
        let add = adw::ButtonRow::builder().title("Add Folder…").start_icon_name("list-add-symbolic").build();
        let me = self.clone();
        add.connect_activated(move |_| {
            if let Some(w) = me.window.upgrade() {
                let me = me.clone();
                w.choose_folder(move || me.fill());
            }
        });
        rows.push(add.upcast());
        rows.iter().for_each(|r| self.group.add(r));
        self.rows.replace(rows);
    }

    fn ask_to_remove(self: &Rc<Self>, path: &str) {
        let body = "Its books disappear from the library. Your files are not touched, and your place in the books comes \
                    back if you add them again.";
        let ask = adw::AlertDialog::new(Some("Remove Folder?"), Some(body));
        ask.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        ask.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let (me, path) = (self.clone(), path.to_string());
        ask.connect_response(Some("remove"), move |_, _| {
            me.app.remove_folder(&path);
            me.fill();
        });
        ask.present(Some(&self.group));
    }
}

pub fn preferences(app: &Rc<Lectern>, window: &Rc<MainWindow>) -> adw::PreferencesDialog {
    let dialog = adw::PreferencesDialog::builder().search_enabled(false).build();
    let page = adw::PreferencesPage::builder().title("Playback").icon_name("media-playback-start-symbolic").build();
    let skip = group("Skip Buttons", None);
    let seconds = (5.0, 300.0, 5.0);
    let fine = "Seconds, for the small buttons and Shift+arrow keys";
    let rows = [
        spin(app, "Skip Back", "Seconds", seconds, "skip_back"),
        spin(app, "Skip Forward", "Seconds", seconds, "skip_forward"),
        spin(app, "Fine Skip", fine, seconds, "fine_skip"),
    ];
    for row in rows {
        let w = Rc::downgrade(window);
        row.connect_value_notify(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh_skips();
            }
        });
        skip.add(&row);
    }
    page.add(&skip);
    let resume = group("Resuming", Some("Go back a little when you return after a long break."));
    resume.add(&switch(app, "Rewind After Long Pauses", "", "rewind_on_resume"));
    let when = "Minutes before rewinding kicks in";
    resume.add(&spin(app, "Pause Length", when, (1.0, 720.0, 1.0), "rewind_after_minutes"));
    resume.add(&spin(app, "Rewind By", "Seconds", seconds, "rewind_seconds"));
    page.add(&resume);
    let sleep = group("Sleep Timer", None);
    sleep.add(&switch(app, "Fade Out", "Lower the volume gradually before stopping", "sleep_fade"));
    sleep.add(&spin(app, "Fade Length", "Seconds", seconds, "sleep_fade_seconds"));
    sleep.add(&spin(app, "Rewind When Timer Ends", "Seconds", (0.0, 600.0, 5.0), "sleep_rewind_seconds"));
    if app.screen.available() {
        let (title, back) =
            ("Screen and Keyboard Light Off When Timer Ends", "Back on when you touch the keyboard or mouse");
        sleep.add(&switch(app, title, back, "sleep_end_screen_off"));
        sleep.add(&switch(app, "Screen and Keyboard Light Off When Timer Starts", "", "sleep_screen_off"));
    }
    page.add(&sleep);
    page.add(&appearance(app));
    let general = group("Window", None);
    let what = "Closing the window while a book plays keeps it playing; use media keys or reopen Lectern";
    general.add(&switch(app, "Keep Playing When Closed", what, "background_playback"));
    page.add(&general);
    dialog.add(&page);

    let page = adw::PreferencesPage::builder().title("Library").icon_name("folder-music-symbolic").build();
    let folders = Rc::new(Folders {
        group: group("Library Folders", Some("Watched for new, moved and removed books.")),
        rows: RefCell::default(),
        app: app.clone(),
        window: Rc::downgrade(window),
    });
    folders.fill();
    page.add(&folders.group);
    let actions = adw::PreferencesGroup::new();
    let rescan = adw::ButtonRow::builder().title("Rescan Library").start_icon_name("view-refresh-symbolic").build();
    let a = app.clone();
    rescan.connect_activated(move |_| a.rescan());
    actions.add(&rescan);
    page.add(&actions);
    let art = group("Cover Art", Some("Searches iTunes, Open Library and Google Books."));
    let what = "Search for covers when books without art are imported";
    art.add(&switch(app, "Find Missing Covers Online", what, "cover_auto_fetch"));
    let what = "Otherwise use “Find Cover” to choose yourself";
    art.add(&switch(app, "Automatically Pick Best Match", what, "cover_auto_pick"));
    let what = "Ask after choosing a cover; files are never changed without asking";
    art.add(&switch(app, "Offer to Embed Covers Into Files", what, "cover_embed"));
    page.add(&art);
    dialog.add(&page);
    dialog
}

fn appearance(app: &Rc<Lectern>) -> adw::PreferencesGroup {
    let system = ("system", "System", "Follow your desktop's light/dark and accent colour");
    let choices: Vec<_> =
        [system].into_iter().chain(themes::PALETTES.iter().map(|p| (p.id, p.name, p.blurb))).collect();
    let names: Vec<&str> = choices.iter().map(|c| c.1).collect();
    let row = adw::ComboRow::builder().title("Theme").model(&gtk::StringList::new(&names)).build();
    let now = app.text("theme");
    let i = choices.iter().position(|c| c.0 == now).unwrap_or(0);
    row.set_selected(i as u32);
    row.set_subtitle(choices[i].2);
    let app = app.clone();
    row.connect_selected_notify(move |r| {
        if let Some(c) = choices.get(r.selected() as usize) {
            r.set_subtitle(c.2);
            app.set_theme(c.0);
        }
    });
    let look = group("Appearance", None);
    look.add(&row);
    look
}

// --------------------------------------------------------------- statistics
type Day = (chrono::NaiveDate, f64);

fn draw_chart(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    days: &[Day],
) -> Result<(), gtk::cairo::Error> {
    use std::f64::consts::PI;
    let accent = adw::StyleManager::default().accent_color_rgba();
    let text = area.color();
    let (bottom, top) = (h - 18.0, 14.0);
    let peak = days.iter().map(|d| d.1).fold(1800.0, f64::max); // half an hour at least
    let slot = w / days.len() as f64;
    let bar = (slot * 0.6).min(26.0);
    let layout = area.create_pango_layout(None);
    for (i, (day, seconds)) in days.iter().enumerate() {
        let x = i as f64 * slot + (slot - bar) / 2.0;
        if *seconds > 0.0 {
            let height = ((bottom - top) * seconds / peak).max(3.0);
            let (r, y) = ((bar / 2.0).min(height / 2.0).min(6.0), bottom - height);
            cr.new_sub_path();
            cr.arc(x + r, y + r, r, PI, 1.5 * PI);
            cr.arc(x + bar - r, y + r, r, 1.5 * PI, 0.0);
            cr.line_to(x + bar, bottom);
            cr.line_to(x, bottom);
            cr.close_path();
            let alpha = if i + 1 == days.len() { 1.0 } else { 0.55 };
            cr.set_source_rgba(accent.red().into(), accent.green().into(), accent.blue().into(), alpha);
            cr.fill()?;
        }
        layout.set_text(&day.format("%a").to_string()[..1]);
        cr.move_to(i as f64 * slot + (slot - f64::from(layout.pixel_size().0)) / 2.0, bottom + 2.0);
        cr.set_source_rgba(text.red().into(), text.green().into(), text.blue().into(), 0.55);
        pangocairo::functions::show_layout(cr, &layout);
    }
    Ok(())
}

pub fn statistics(app: &Rc<Lectern>) -> adw::Dialog {
    fn read<T: Default>(r: lectern_core::db::Result<T>) -> T {
        r.unwrap_or_else(|e| {
            log::error!("cannot read the statistics: {e}");
            T::default()
        })
    }
    let now = chrono::Local::now().date_naive();
    let since = now - chrono::Days::new(30);
    let by_day = read(app.db.listening_by_day(&since.to_string()));
    let days = stats::last_days(&by_day, 14, now);
    let week: f64 = days[7..].iter().map(|d| d.1).sum();
    let page = adw::PreferencesPage::new();
    let summary = adw::PreferencesGroup::new();
    let grid =
        gtk::Grid::builder().column_homogeneous(true).column_spacing(12).row_spacing(12).margin_bottom(6).build();
    let tiles = [
        ("Today", stats::hours_minutes(by_day.get(&today()).copied().unwrap_or(0.0))),
        ("This Week", stats::hours_minutes(week)),
        ("Day Streak", stats::streak(&read(app.db.listening_days()), now).to_string()),
        ("Total", stats::hours_minutes(read(app.db.listening_total()))),
        ("Books Finished", read(app.db.finished_count()).to_string()),
    ];
    for (i, (name, value)) in tiles.iter().enumerate() {
        let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2);
        let b = b.css_classes(["card", "stat-tile"]).build();
        b.append(&gtk::Label::builder().label(value).css_classes(["title-2", "numeric"]).build());
        b.append(&gtk::Label::builder().label(*name).css_classes(["caption", "dim-label"]).build());
        grid.attach(&b, i as i32 % 3, i as i32 / 3, 1, 1);
    }
    summary.add(&grid);
    page.add(&summary);

    let chart = group("Last Two Weeks", None);
    let area = gtk::DrawingArea::builder().content_height(150).hexpand(true).margin_top(12).margin_bottom(8);
    let area = area.margin_start(12).margin_end(12).build();
    let spoken: Vec<String> =
        days.iter().map(|(d, s)| format!("{}: {} min", d.format("%a %d"), (s / 60.0) as i64)).collect();
    let spoken = format!("Listening time per day, last two weeks: {}", spoken.join(", "));
    area.update_property(&[gtk::accessible::Property::Label(&spoken)]);
    area.set_draw_func(move |area, cr, w, h| {
        if let Err(e) = draw_chart(area, cr, w.into(), h.into(), &days) {
            log::debug!("cannot draw the chart: {e}");
        }
    });
    let frame = gtk::Box::builder().css_classes(["card"]).margin_bottom(6).build();
    frame.append(&area);
    chart.add(&frame);
    page.add(&chart);

    let most = read(app.db.listening_by_book(5));
    if !most.is_empty() {
        let g = group("Most Listened", None);
        let list = boxed_list();
        for (_, title, seconds) in most {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&title)).build();
            let time =
                gtk::Label::builder().label(stats::hours_minutes(seconds)).css_classes(["dim-label", "numeric"]);
            row.add_suffix(&time.build());
            list.append(&row);
        }
        g.add(&list);
        page.add(&g);
    }
    dialog("Listening Stats", 520, &page)
}
