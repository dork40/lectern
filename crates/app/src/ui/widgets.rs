//! Small widgets used in several places.
use crate::app::Lectern;
use crate::events::Event;
use adw::prelude::*;
use gtk::{gdk, glib};
use lectern_core::cast::Device;
use lectern_core::effects::{EQ_LABELS, EffectSettings, PITCH_RANGE, TONE_RANGE};
use lectern_core::sleeptimer::Mode;
use lectern_core::text::format_time;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Shown, and not in a minimized or covered window (Wayland keeps those mapped).
pub fn on_screen(widget: &impl IsA<gtk::Widget>) -> bool {
    let hidden = gdk::ToplevelState::SUSPENDED | gdk::ToplevelState::MINIMIZED;
    let surface = widget.root().and_then(|r| r.native()).and_then(|n| n.surface());
    let toplevel = surface.and_then(|s| s.downcast::<gdk::Toplevel>().ok());
    widget.is_mapped() && toplevel.is_none_or(|t| !t.state().intersects(hidden))
}

/// The smallest part of a bar's length that can be seen: one pixel of the screen.
pub fn visible_step(widget: &impl IsA<gtk::Widget>) -> f64 {
    1.0 / f64::from((widget.width() * widget.scale_factor()).max(1))
}

/// Setting a bar draws the window again every time; in a ten hour book it moves a pixel in half a minute.
pub fn move_bar(bar: &gtk::ProgressBar, fraction: f64) {
    if (bar.fraction() - fraction).abs() >= visible_step(bar) || bar.width() == 0 {
        bar.set_fraction(fraction);
    }
}

pub fn thin_bar() -> gtk::ProgressBar {
    gtk::ProgressBar::builder().css_classes(["thin"]).build()
}

pub fn label(css: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.0).css_classes(css.to_vec()).build()
}

pub fn play_icon(playing: bool) -> &'static str {
    if playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" }
}

/// Setting an icon builds the button's picture again, so only when it is another one.
pub fn set_icon(button: &gtk::Button, name: &str) {
    if button.icon_name().is_none_or(|n| n != name) {
        button.set_icon_name(name);
    }
}

// ------------------------------------------------------------- skip buttons
/// A round arrow with the number of seconds in it.
#[derive(Clone)]
pub struct SkipButton {
    pub button: gtk::Button,
    number: gtk::Label,
    app: Rc<Lectern>,
    forward: bool,
    fine: bool,
}

impl SkipButton {
    pub fn new(app: &Rc<Lectern>, forward: bool, css: &str, fine: bool) -> Self {
        let button =
            gtk::Button::builder().css_classes(["circular", "flat", "skip"]).valign(gtk::Align::Center).build();
        if !css.is_empty() {
            button.add_css_class(css);
        }
        let icon = if forward { "lectern-forward-symbolic" } else { "lectern-rewind-symbolic" };
        let overlay = gtk::Overlay::builder().child(&gtk::Image::from_icon_name(icon)).build();
        let number = gtk::Label::builder().css_classes(["skip-seconds", "numeric"]).halign(gtk::Align::Center);
        let number = number.valign(gtk::Align::Center).can_target(false).build();
        overlay.add_overlay(&number);
        button.set_child(Some(&overlay));
        let me = Self { button, number, app: app.clone(), forward, fine };
        let m = me.clone();
        me.button.connect_clicked(move |_| {
            m.app.player.skip(if m.forward { m.seconds() } else { -m.seconds() });
        });
        me.refresh();
        me
    }

    fn seconds(&self) -> f64 {
        self.app.number(match (self.fine, self.forward) {
            (true, _) => "fine_skip",
            (false, true) => "skip_forward",
            (false, false) => "skip_back",
        })
    }

    pub fn refresh(&self) {
        let n = self.seconds() as i64;
        let minutes = n >= 60 && n % 60 == 0;
        let short = if minutes { format!("{}m", n / 60) } else { n.to_string() };
        if short.len() > 2 {
            self.number.add_css_class("long");
        } else {
            self.number.remove_css_class("long");
        }
        self.number.set_label(&short);
        let amount = match n {
            60 => "1 Minute".to_string(),
            _ if minutes => format!("{} Minutes", n / 60),
            _ => format!("{n} Seconds"),
        };
        let (verb, arrow) = if self.forward { ("Forward", "→") } else { ("Back", "←") };
        let shift = if self.fine { "Shift+" } else { "" };
        self.button.set_tooltip_text(Some(&format!("{verb} {amount} ({shift}{arrow})")));
    }
}

// -------------------------------------------------------------- sleep timer
/// A moon while nothing runs; else the time left, with "+5" and a button to stop.
#[derive(Clone)]
pub struct TimerIndicator {
    pub stack: gtk::Stack,
    label: gtk::Label,
    extend: gtk::Button,
    cancel: gtk::Button,
    compact: Rc<Cell<bool>>,
    app: Rc<Lectern>,
    /// For pages that go away: what to disconnect.
    pub handler: u64,
}

impl TimerIndicator {
    pub fn new(app: &Rc<Lectern>) -> Self {
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .hhomogeneous(false)
            .interpolate_size(true)
            .valign(gtk::Align::Center)
            .build();
        let button = |action: &str, tip: &str, css: &[&str]| {
            gtk::Button::builder().action_name(action).tooltip_text(tip).css_classes(css.to_vec()).build()
        };
        let idle = button("app.sleep-timer", "Sleep Timer (Ctrl+T)", &[]);
        idle.set_icon_name("lectern-sleep-symbolic");
        stack.add_named(&idle, Some("idle"));
        let running = gtk::Box::builder().css_classes(["timer-pill"]).spacing(2).build();
        let label = gtk::Label::builder().css_classes(["numeric", "timer-label"]).build();
        let open = button("app.sleep-timer", "Change Sleep Timer", &["flat", "timer-open"]);
        let content = gtk::Box::builder().spacing(6).build();
        content.append(&gtk::Image::from_icon_name("lectern-sleep-symbolic"));
        content.append(&label);
        open.set_child(Some(&content));
        let extend = button("app.sleep-extend", "Add 5 Minutes", &["flat", "timer-extend"]);
        extend.set_label("+5");
        let cancel = button("app.sleep-cancel", "Cancel Sleep Timer", &["flat", "circular"]);
        cancel.set_icon_name("window-close-symbolic");
        for w in [&open, &extend, &cancel] {
            running.append(w);
        }
        stack.add_named(&running, Some("running"));
        let mut me = Self { stack, label, extend, cancel, compact: Rc::default(), app: app.clone(), handler: 0 };
        let m = me.clone();
        me.handler = app.events.connect(move |e| match e {
            Event::Sleep => m.sync(),
            Event::SleepTick(left) => m.show(*left),
            _ => {}
        });
        me.sync();
        me
    }

    pub fn is_compact(&self) -> bool {
        self.compact.get()
    }

    /// Windows as narrow as a phone: only the time. A click on it opens the dialog.
    pub fn set_compact(&self, compact: bool) {
        self.compact.set(compact);
        self.extend.set_visible(!compact);
        self.cancel.set_visible(!compact);
        self.sync();
    }

    fn sync(&self) {
        let left = self.app.sleep.remaining();
        self.stack.set_visible_child_name(if left.is_some() { "running" } else { "idle" });
        if let Some(left) = left {
            self.show(left);
        }
    }

    fn show(&self, left: f64) {
        let time = format_time(left, false);
        let chapter = self.app.sleep.mode() == Some(Mode::Chapter) && !self.is_compact();
        let text = if chapter { format!("Chapter end · {time}") } else { time };
        if self.label.label() != text {
            self.label.set_label(&text);
        }
    }
}

// -------------------------------------------------------------------- speed
pub fn format_rate(rate: f64) -> String {
    let text = format!("{rate:.2}");
    let short = text.trim_end_matches('0');
    if short.ends_with('.') { format!("{short}0×") } else { format!("{short}×") }
}

fn popover_box(width: i32, spacing: i32) -> gtk::Box {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).width_request(width);
    b.margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build()
}

pub fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build()
}

pub fn speed_button(app: &Rc<Lectern>) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().tooltip_text("Playback Speed").valign(gtk::Align::Center);
    let button = button.css_classes(["flat", "numeric"]).build();
    let content = popover_box(280, 12);
    let value = gtk::Label::builder().css_classes(["title-2", "numeric"]).build();
    content.append(&value);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.5, 3.0, 0.05);
    scale.set_draw_value(false);
    for mark in [1.0, 1.5, 2.0, 2.5] {
        scale.add_mark(mark, gtk::PositionType::Bottom, None);
    }
    content.append(&scale);
    let presets = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true);
    let presets = presets.max_children_per_line(6).min_children_per_line(3).column_spacing(6).row_spacing(6).build();
    for rate in [0.8, 1.0, 1.25, 1.5, 1.75, 2.0] {
        let b = gtk::Button::builder().label(format_rate(rate)).css_classes(["pill", "small-pill"]).build();
        let app = app.clone();
        b.connect_clicked(move |_| app.set_rate(rate));
        presets.append(&b);
    }
    content.append(&presets);
    if app.player.fx.can_skip_silence() {
        let list = boxed_list();
        let row = adw::SwitchRow::builder().title("Skip Silence").subtitle("Shorten long pauses");
        let row = row.active(app.flag("skip_silence")).build();
        let a = app.clone();
        row.connect_active_notify(move |r| a.set_skip_silence(r.is_active()));
        list.append(&row);
        content.append(&list);
    }
    button.set_popover(Some(&gtk::Popover::builder().child(&content).build()));
    let syncing = Rc::new(Cell::new(false));
    let (a, s) = (app.clone(), syncing.clone());
    scale.connect_value_changed(move |scale| {
        if !s.get() {
            a.set_rate((scale.value() * 20.0).round() / 20.0);
        }
    });
    let (a, b) = (app.clone(), button.clone());
    let sync = move || {
        let rate = a.player.rate();
        syncing.set(true);
        scale.set_value(rate);
        syncing.set(false);
        b.set_label(&format_rate(rate));
        value.set_label(&format_rate(rate));
    };
    sync();
    app.events.connect(move |e| {
        if matches!(e, Event::Rate) {
            sync();
        }
    });
    button
}

// ------------------------------------------------------------------ effects
fn format_db(v: f64) -> String {
    match v.round() as i64 {
        0 => "0 dB".into(),
        n => format!("{n:+} dB"),
    }
}

fn format_pitch(v: f64) -> String {
    if v.abs() < 0.01 {
        "Natural".into()
    } else if v.fract() == 0.0 {
        format!("{v:+.0} st")
    } else {
        format!("{v:+.1} st")
    }
}

type Changed = Rc<dyn Fn()>;

struct ToneSlider {
    scale: gtk::Scale,
    value: gtk::Label,
    format: fn(f64) -> String,
}

impl ToneSlider {
    fn set(&self, v: f64) {
        self.scale.set_value(v);
        self.value.set_label(&(self.format)(self.scale.value()));
    }
}

/// `range`: how far it goes to both sides, `step`: 0.5 or 1.
fn tone_slider(
    to: &gtk::Box,
    title: &str,
    detail: Option<&str>,
    range: f64,
    step: f64,
    small: bool,
    changed: &Changed,
) -> ToneSlider {
    let head = gtk::Box::builder().spacing(6).margin_top(if small { 2 } else { 8 }).build();
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    let name = label(if small { &["caption"] } else { &[] });
    name.set_label(title);
    text.append(&name);
    if let Some(d) = detail {
        let l = label(&["caption", "dim-label"]);
        l.set_label(d);
        text.append(&l);
    }
    head.append(&text);
    let value = gtk::Label::builder().css_classes(["numeric", "dim-label"]).valign(gtk::Align::Center).build();
    head.append(&value);
    to.append(&head);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, -range, range, step);
    scale.set_draw_value(false);
    scale.set_digits(i32::from(step < 1.0));
    scale.add_mark(0.0, gtk::PositionType::Bottom, None);
    scale.set_has_origin(false);
    let format = if step < 1.0 { format_pitch } else { format_db };
    let (l, c) = (value.clone(), changed.clone());
    scale.connect_value_changed(move |s| {
        let snapped = (s.value() / step).round() * step;
        if (snapped - s.value()).abs() > 1e-6 {
            s.set_value(snapped); // comes back here
            return;
        }
        l.set_label(&format(snapped));
        c();
    });
    to.append(&scale);
    ToneSlider { scale, value, format }
}

struct Effects {
    boost: gtk::Scale,
    boost_label: gtk::Label,
    clarity: adw::SwitchRow,
    night: adw::SwitchRow,
    per_book: adw::SwitchRow,
    pitch: ToneSlider,
    bass: ToneSlider,
    treble: ToneSlider,
    eq_on: adw::SwitchRow,
    eq: Vec<ToneSlider>,
    eq_box: gtk::Box,
    reset: gtk::Button,
    button: gtk::MenuButton,
    syncing: Cell<bool>,
    app: Rc<Lectern>,
}

/// Volume boost, voice clarity, night mode, tone and equalizer; for all books or only this one.
pub fn audio_button(app: &Rc<Lectern>) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().icon_name("audio-volume-high-symbolic");
    let button = button.tooltip_text("Audio Boost & Effects").valign(gtk::Align::Center).build();
    let content = popover_box(320, 6);
    let heading = |text: &str| {
        let l = label(&["heading"]);
        l.set_label(text);
        l.set_hexpand(true);
        l
    };
    let head = gtk::Box::builder().spacing(6).build();
    head.append(&heading("Volume Boost"));
    let boost_label = gtk::Label::builder().css_classes(["numeric", "dim-label"]).build();
    head.append(&boost_label);
    content.append(&head);
    let boost = gtk::Scale::with_range(gtk::Orientation::Horizontal, 100.0, 300.0, 5.0);
    boost.set_draw_value(false);
    for m in [100, 150, 200, 250, 300] {
        let text = format!("{m}%");
        boost.add_mark(f64::from(m), gtk::PositionType::Bottom, (m % 100 == 0).then_some(text.as_str()));
    }
    content.append(&boost);

    // filled once all the controls exist
    let on_change: Rc<std::cell::OnceCell<std::rc::Weak<Effects>>> = Rc::default();
    let c = on_change.clone();
    let changed: Changed = Rc::new(move || {
        if let Some(e) = c.get().and_then(std::rc::Weak::upgrade) {
            e.changed();
        }
    });
    let switch = |list: &gtk::ListBox, title: &str, subtitle: &str| {
        let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
        let c = changed.clone();
        row.connect_active_notify(move |_| c());
        list.append(&row);
        row
    };
    let c = changed.clone();
    boost.connect_value_changed(move |_| c());
    let list = boxed_list();
    list.set_margin_top(6);
    let clarity = switch(&list, "Voice Clarity", "Lift speech, cut low rumble");
    let night = switch(&list, "Night Mode", "Even out quiet and loud passages");
    let per_book = switch(&list, "Only for This Book", "Otherwise applies to all books");
    content.append(&list);
    let head = gtk::Box::builder().spacing(6).margin_top(12).build();
    head.append(&heading("Tone"));
    let reset = gtk::Button::builder().label("Reset").css_classes(["flat"]).valign(gtk::Align::Center).build();
    head.append(&reset);
    content.append(&head);
    let range = TONE_RANGE as f64;
    let voice = Some("Deeper or higher voice, same speed");
    let pitch = tone_slider(&content, "Pitch", voice, PITCH_RANGE, 0.5, false, &changed);
    let bass = tone_slider(&content, "Bass", None, range, 1.0, false, &changed);
    let treble = tone_slider(&content, "Treble", None, range, 1.0, false, &changed);
    let list = boxed_list();
    list.set_margin_top(10);
    let eq_on = switch(&list, "Equalizer", "Six bands, tuned to your ears or headphones");
    content.append(&list);
    let eq_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let eq = EQ_LABELS.iter().map(|l| tone_slider(&eq_box, l, None, range, 1.0, true, &changed)).collect();
    content.append(&eq_box);
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&content);
    let scroller = scroller.propagate_natural_height(true).max_content_height(620).build();
    let popover = gtk::Popover::builder().child(&scroller).build();
    button.set_popover(Some(&popover));

    let e = Rc::new(Effects {
        boost,
        boost_label,
        clarity,
        night,
        per_book,
        pitch,
        bass,
        treble,
        eq_on,
        eq,
        eq_box,
        reset,
        button: button.clone(),
        syncing: Cell::new(false),
        app: app.clone(),
    });
    let _ = on_change.set(Rc::downgrade(&e));
    let f = e.clone();
    e.reset.connect_clicked(move |_| {
        f.syncing.set(true);
        [&f.pitch, &f.bass, &f.treble].into_iter().chain(&f.eq).for_each(|s| s.set(0.0));
        f.syncing.set(false);
        f.changed();
    });
    let f = e.clone();
    popover.connect_show(move |_| f.sync());
    e.sync();
    app.events.connect(move |event| {
        if matches!(event, Event::Book) {
            e.sync();
        }
    });
    button
}

impl Effects {
    fn sync(&self) {
        let book = self.app.player.book();
        let (s, own) = self.app.effects_for(book.as_deref());
        self.syncing.set(true);
        self.boost.set_value(s.boost * 100.0);
        self.clarity.set_active(s.voice_clarity);
        self.night.set_active(s.night_mode);
        self.pitch.set(s.pitch);
        self.bass.set(s.bass as f64);
        self.treble.set(s.treble as f64);
        self.eq_on.set_active(s.eq_on);
        for (slider, gain) in self.eq.iter().zip(s.eq) {
            slider.set(gain as f64);
        }
        self.per_book.set_active(own);
        self.per_book.set_sensitive(book.is_some());
        self.syncing.set(false);
        self.show(&s);
    }

    fn show(&self, s: &EffectSettings) {
        self.eq_box.set_visible(s.eq_on);
        self.reset.set_visible(!s.tone_neutral());
        self.boost_label.set_label(&format!("{:.0}%", s.boost * 100.0));
        if s.active() {
            self.button.add_css_class("accent");
        } else {
            self.button.remove_css_class("accent");
        }
    }

    fn changed(&self) {
        if self.syncing.get() {
            return;
        }
        let db = |s: &ToneSlider| s.scale.value().round() as i64;
        let mut eq = [0; 6];
        eq.iter_mut().zip(&self.eq).for_each(|(g, s)| *g = db(s));
        let s = EffectSettings {
            boost: self.boost.value() / 100.0,
            voice_clarity: self.clarity.is_active(),
            night_mode: self.night.is_active(),
            pitch: (self.pitch.scale.value() * 2.0).round() / 2.0,
            bass: db(&self.bass),
            treble: db(&self.treble),
            eq,
            eq_on: self.eq_on.is_active(),
        };
        self.app.set_effects(&s, self.per_book.is_active());
        self.show(&s);
    }
}

// ----------------------------------------------------------- other devices
fn device_row(title: &str, subtitle: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(title)).activatable(true).build();
    if !subtitle.is_empty() {
        row.set_subtitle(&glib::markup_escape_text(subtitle));
    }
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

/// "Play On": this computer, a Chromecast, a TV or a speaker.
pub fn cast_button(app: &Rc<Lectern>) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().icon_name("lectern-cast-symbolic").tooltip_text("Play On…");
    let button = button.valign(gtk::Align::Center).build();
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).width_request(330);
    let content = content.margin_top(10).margin_bottom(10).margin_start(10).margin_end(10).build();
    let heading = label(&["heading"]);
    heading.set_label("Play On");
    heading.set_margin_start(6);
    content.append(&heading);
    let list = boxed_list();
    content.append(&list);
    let note = label(&["caption", "dim-label"]);
    note.set_wrap(true);
    note.set_max_width_chars(40);
    note.set_margin_start(6);
    note.set_margin_end(6);
    content.append(&note);
    let popover = gtk::Popover::builder().child(&content).build();
    button.set_popover(Some(&popover));

    // what the rows stand for; the first one is this computer
    let shown: Rc<RefCell<Vec<Device>>> = Rc::default();
    let (a, l, s) = (app.clone(), list.clone(), shown.clone());
    let fill = Rc::new(move || {
        l.remove_all();
        let current = a.player.cast_name();
        let connecting = a.cast.connecting();
        let add = |row: &adw::ActionRow, active: bool, busy: bool| {
            row.set_activatable(!active && !busy);
            if busy {
                row.add_suffix(&adw::Spinner::new());
            } else if active {
                let mark = gtk::Image::from_icon_name("lectern-finished-symbolic");
                mark.add_css_class("accent");
                row.add_suffix(&mark);
            }
            l.append(row);
        };
        add(&device_row("This Computer", "", "lectern-speakers-symbolic"), current.is_none(), false);
        let devices = a.cast.devices();
        for d in &devices {
            let is = |name: &Option<String>| name.as_ref() == Some(&d.name);
            add(&device_row(&d.name, &d.subtitle, d.icon()), is(&current), is(&connecting));
        }
        let looking = a.cast.scanning();
        if looking || devices.is_empty() {
            let text = if looking { "Looking for TVs and speakers…" } else { "No TVs or speakers found" };
            let row = adw::ActionRow::builder().title(text).activatable(false).sensitive(false).build();
            if looking {
                row.add_suffix(&adw::Spinner::new());
            }
            l.append(&row);
        }
        s.replace(devices);
        note.set_label(if current.is_some() && !a.player.cast_supports_effects() {
            "Audio boost and effects don't apply on Chromecast."
        } else {
            "Chromecast, Google TV, Roku TVs and DLNA/UPnP devices (smart TVs, Sonos, Kodi) are supported."
        });
    });
    fill();
    let (a, f) = (app.clone(), fill.clone());
    popover.connect_show(move |_| {
        a.cast.discover();
        f();
    });
    let (a, p) = (app.clone(), popover.clone());
    list.connect_row_activated(move |_, row| {
        if row.index() == 0 {
            a.player.stop_casting();
            p.popdown();
            return;
        }
        let device = shown.borrow().get(row.index() as usize - 1).cloned();
        if let Some(d) = device {
            a.cast_to(d);
        }
    });
    let (a, b) = (app.clone(), button.clone());
    let was_connecting = Cell::new(false);
    app.events.connect(move |e| match e {
        Event::Casting => {
            if a.player.cast_name().is_some() {
                b.add_css_class("accent");
            } else {
                b.remove_css_class("accent");
            }
            fill();
        }
        Event::Devices => {
            fill();
            let connecting = a.cast.connecting().is_some();
            if was_connecting.replace(connecting) && !connecting {
                popover.popdown();
            }
        }
        _ => {}
    });
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_and_tones_as_text() {
        assert_eq!([1.0, 1.25, 0.8, 1.5].map(format_rate), ["1.0×", "1.25×", "0.8×", "1.5×"]);
        assert_eq!([0.0, 3.0, -12.0].map(format_db), ["0 dB", "+3 dB", "-12 dB"]);
        assert_eq!([0.0, 2.0, -0.5].map(format_pitch), ["Natural", "+2 st", "-0.5 st"]);
    }
}
