//! Cover pictures: loaded in the background, kept as thumbnails on disk; drawn covers for books without one.
use gtk::{gdk, gdk_pixbuf, gio, glib, graphene, gsk, pango, prelude::*, subclass::prelude::*};
use lectern_core::color::{self, Rgb};
use lectern_core::consts::Dirs;
use lectern_core::models::Book;
use lectern_core::pyjson::float_repr;
use sha1::{Digest, Sha1};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

/// The largest scale of all monitors, rounded up, so covers stay crisp.
fn display_scale() -> i32 {
    let Some(monitors) = gdk::Display::default().map(|d| d.monitors()) else { return 1 };
    let scale = |m: glib::Object| m.downcast::<gdk::Monitor>().map_or(1, |m| m.scale().ceil() as i32);
    monitors.iter::<glib::Object>().flatten().map(scale).max().unwrap_or(1).max(1)
}

/// The same thumbnails, under the same names, as the Python version's.
fn thumbnail(thumbs: &Path, path: &str, size: i32) -> Result<gdk_pixbuf::Pixbuf, Box<dyn std::error::Error>> {
    let time = std::fs::metadata(path)?.modified()?.duration_since(std::time::UNIX_EPOCH)?;
    let time = time.as_secs() as f64 + 1e-9 * f64::from(time.subsec_nanos());
    let key = lectern_core::scanner::hex(&Sha1::digest(format!("{path}|{}|{size}", float_repr(time))));
    let cached = thumbs.join(format!("{key}.png"));
    if let Ok(p) = gdk_pixbuf::Pixbuf::from_file(&cached) {
        return Ok(p);
    }
    let p = gdk_pixbuf::Pixbuf::from_file_at_scale(path, size, size, true)?;
    let tmp = thumbs.join(format!("{key}.{}.tmp", std::process::id()));
    let saved = p.savev(&tmp, "png", &[("compression", "3")]).is_ok() && std::fs::rename(&tmp, &cached).is_ok();
    if !saved {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(p)
}

fn dominant(p: &gdk_pixbuf::Pixbuf) -> Option<Rgb> {
    let small = p.scale_simple(24, 24, gdk_pixbuf::InterpType::Bilinear)?;
    let (bytes, row, n) = (small.read_pixel_bytes(), small.rowstride() as usize, small.n_channels() as usize);
    let at = |x: usize, y: usize, c: usize| f64::from(bytes[y * row + x * n + c]) / 255.0;
    color::dominant((0..24 * 24).map(|i| (at(i % 24, i / 24, 0), at(i % 24, i / 24, 1), at(i % 24, i / 24, 2))))
}

type Waiting = Vec<Box<dyn FnOnce(Option<gdk::Texture>)>>;

#[derive(Default)]
struct Textures {
    ready: RefCell<HashMap<(String, i32), Option<gdk::Texture>>>,
    colors: RefCell<HashMap<String, Rgb>>,
    waiting: RefCell<HashMap<(String, i32), Waiting>>,
    /// When the picture that is shown was written.
    written: RefCell<HashMap<String, Option<SystemTime>>>,
    /// How often another picture took its place.
    replaced: RefCell<HashMap<String, u64>>,
}

thread_local! {
    static TEXTURES: Rc<Textures> = Rc::default();
}

pub fn color_of(path: &str) -> Option<Rgb> {
    TEXTURES.with(|t| t.colors.borrow().get(path).copied())
}

/// The file has another picture now.
pub fn forget(path: &str) {
    TEXTURES.with(|t| {
        t.ready.borrow_mut().retain(|(p, _), _| p != path);
        t.colors.borrow_mut().remove(path);
        t.written.borrow_mut().remove(path);
        *t.replaced.borrow_mut().entry(path.into()).or_default() += 1;
    });
}

/// Another number after the picture was replaced, for whatever is kept.
pub fn version(path: &str) -> u64 {
    TEXTURES.with(|t| t.replaced.borrow().get(path).copied().unwrap_or(0))
}

/// None if it isn't there.
fn written(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Loaded covers whose file holds another picture now. One that is gone stays: its drive may only be unplugged.
pub async fn replaced() -> Vec<String> {
    let known = TEXTURES.with(|t| t.written.borrow().clone());
    let look = move || {
        let other = |(path, before): &(String, _)| written(path).is_some_and(|now| Some(now) != *before);
        known.into_iter().filter(other).map(|k| k.0).collect()
    };
    gio::spawn_blocking(look).await.unwrap_or_default()
}

fn ready(path: &str, size: i32) -> Option<gdk::Texture> {
    TEXTURES.with(|t| t.ready.borrow().get(&(path.to_string(), size)).cloned().flatten())
}

/// Calls back with the picture, or None if there is none; at once if it is loaded already.
pub fn load(path: &str, size: i32, done: impl FnOnce(Option<gdk::Texture>) + 'static) {
    let t = TEXTURES.with(Rc::clone);
    let key = (path.to_string(), size);
    let found = t.ready.borrow().get(&key).cloned();
    if let Some(texture) = found {
        done(texture);
        return;
    }
    if let Some(list) = t.waiting.borrow_mut().get_mut(&key) {
        list.push(Box::new(done));
        return;
    }
    t.waiting.borrow_mut().insert(key.clone(), vec![Box::new(done)]);
    let (thumbs, file) = (Dirs::from_env().thumbs(), key.0.clone());
    glib::spawn_future_local(async move {
        let look = file.clone();
        let time = gio::spawn_blocking(move || written(&look)).await.ok().flatten();
        let work = move || match thumbnail(&thumbs, &file, size) {
            Ok(p) => {
                let format = if p.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                let bytes = p.read_pixel_bytes();
                let texture = gdk::MemoryTexture::new(p.width(), p.height(), format, &bytes, p.rowstride() as usize);
                Some((texture.upcast::<gdk::Texture>(), dominant(&p)))
            }
            Err(e) => {
                log::info!("cannot load a cover: {e}");
                None
            }
        };
        let (texture, color) = gio::spawn_blocking(work).await.ok().flatten().unzip();
        if let Some(c) = color.flatten() {
            t.colors.borrow_mut().entry(key.0.clone()).or_insert(c);
        }
        t.ready.borrow_mut().insert(key.clone(), texture.clone());
        t.written.borrow_mut().entry(key.0.clone()).or_insert(time); // the oldest of several sizes
        let waiting = t.waiting.borrow_mut().remove(&key).unwrap_or_default();
        for done in waiting {
            done(texture.clone());
        }
    });
}

fn layout(cr: &gtk::cairo::Context, text: &str, px: f64, bold: bool) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::from_string(if bold { "Sans Bold" } else { "Sans" });
    font.set_absolute_size(px * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    layout.set_text(text);
    layout
}

/// A plain cloth-bound cover: one colour, a darker spine, the title and the author.
fn draw_placeholder(
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    title: &str,
    author: &str,
) -> Result<(), gtk::cairo::Error> {
    let (r, g, b) = color::placeholder(if title.is_empty() { "Untitled" } else { title }, author);
    let title = if title.is_empty() { "Untitled" } else { title };
    cr.set_source_rgb(r, g, b);
    cr.paint()?;
    let spine = (w * 0.055).round_ties_even();
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.22);
    cr.rectangle(0.0, 0.0, spine, h);
    cr.fill()?;
    if w < 90.0 {
        // too small for a title
        let first = title.split_whitespace().filter_map(|w| w.chars().next()).filter(|c| c.is_alphanumeric());
        let initials: String = first.take(2).flat_map(char::to_uppercase).collect();
        let l = layout(cr, if initials.is_empty() { "?" } else { &initials }, w * 0.36, true);
        let (_, e) = l.pixel_extents();
        let (ew, eh, ex, ey) = (f64::from(e.width()), f64::from(e.height()), f64::from(e.x()), f64::from(e.y()));
        cr.move_to((w + spine - ew) / 2.0 - ex, (h - eh) / 2.0 - ey);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
        pangocairo::functions::show_layout(cr, &l);
        return Ok(());
    }
    let pad = w * 0.09;
    let left = spine + pad;
    let room = w - left - pad;
    let sized = |share: f64| {
        let l = layout(cr, title, (w * share).max(8.0), true);
        l.set_width((room * f64::from(pango::SCALE)) as i32);
        l.set_wrap(pango::WrapMode::Word);
        l
    };
    let fits = |l: &pango::Layout| {
        let (_, e) = l.pixel_extents();
        f64::from(e.width()) <= room && f64::from(e.height()) <= h * 0.6
    };
    // the largest size that shows the whole title
    let l = [0.12, 0.105, 0.09, 0.08].into_iter().map(sized).find(fits).unwrap_or_else(|| {
        let l = sized(0.08);
        l.set_wrap(pango::WrapMode::WordChar);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_height((h * 0.6) as i32 * pango::SCALE);
        l
    });
    cr.move_to(left, pad);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    pangocairo::functions::show_layout(cr, &l);
    if !author.is_empty() {
        let l = layout(cr, author, (w * 0.068).max(7.0), false);
        l.set_width((room * f64::from(pango::SCALE)) as i32);
        l.set_ellipsize(pango::EllipsizeMode::End);
        cr.move_to(left, h - pad - f64::from(l.pixel_extents().1.height()));
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.8);
        pangocairo::functions::show_layout(cr, &l);
    }
    Ok(())
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CoverImage {
        pub size: Cell<i32>,
        /// The cover may shrink to this when there is little height.
        pub min_size: Cell<Option<i32>>,
        /// Fills the width it is given.
        pub fluid: Cell<bool>,
        pub load_size: Cell<i32>,
        pub radius: Cell<f32>,
        pub names: RefCell<(String, String)>,
        pub path: RefCell<Option<String>>,
        pub texture: RefCell<Option<gdk::Texture>>,
        pub loading: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CoverImage {
        const NAME: &'static str = "LecternCoverImage";
        type Type = super::CoverImage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for CoverImage {}

    impl WidgetImpl for CoverImage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            match (self.fluid.get(), self.min_size.get()) {
                (true, _) => gtk::SizeRequestMode::HeightForWidth,
                (false, Some(_)) => gtk::SizeRequestMode::WidthForHeight,
                _ => gtk::SizeRequestMode::ConstantSize,
            }
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (size, horizontal) = (self.size.get(), orientation == gtk::Orientation::Horizontal);
            let (min, natural) = match (self.fluid.get(), self.min_size.get()) {
                (true, _) if horizontal => (size.min(120), size),
                (true, _) => {
                    let side = if for_size > 0 { for_size } else { size };
                    (side, side)
                }
                (false, Some(_)) if horizontal && for_size > 0 => (for_size.min(size), for_size.min(size)),
                (false, Some(min)) => (min.min(size), size),
                _ => (size, size),
            };
            (min, natural, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (w, h) = (self.obj().width() as f32, self.obj().height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let rect = graphene::Rect::new(0.0, 0.0, w, h);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, self.radius.get()));
            if let Some(t) = self.texture.borrow().as_ref() {
                let (tw, th) = (t.width() as f32, t.height() as f32);
                let scale = (w / tw).max(h / th);
                let (dw, dh) = (tw * scale, th * scale);
                let bounds = graphene::Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh);
                snapshot.append_scaled_texture(t, gsk::ScalingFilter::Trilinear, &bounds);
            } else if !self.loading.get() {
                // while the picture is on its way, the plain background shows
                let names = self.names.borrow();
                let cr = snapshot.append_cairo(&rect);
                if let Err(e) = draw_placeholder(&cr, w.into(), h.into(), &names.0, &names.1) {
                    log::debug!("cannot draw a cover: {e}");
                }
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    /// A square cover with rounded corners.
    pub struct CoverImage(ObjectSubclass<imp::CoverImage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CoverImage {
    /// `css`: "", "small" or "large".
    pub fn new(size: i32, css: &str, load_size: Option<i32>) -> Self {
        let me: Self = glib::Object::builder().build();
        me.set_halign(gtk::Align::Center);
        me.set_valign(gtk::Align::Start);
        me.add_css_class("cover");
        if !css.is_empty() {
            me.add_css_class(css);
        }
        let i = me.imp();
        i.size.set(size);
        i.load_size.set(load_size.unwrap_or(size) * display_scale());
        i.radius.set(match css {
            "small" => 8.0,
            "large" => 18.0,
            _ => 12.0,
        });
        me
    }

    pub fn fluid(self) -> Self {
        self.set_halign(gtk::Align::Fill);
        self.imp().fluid.set(true);
        self
    }

    pub fn shrinkable(self, min: i32) -> Self {
        self.imp().min_size.set(Some(min));
        self
    }

    pub fn set_size(&self, size: i32) {
        self.imp().size.set(size);
        self.queue_resize();
    }

    pub fn picture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    pub fn has_picture(&self) -> bool {
        self.imp().texture.borrow().is_some()
    }

    /// What to draw while there is no picture.
    pub fn set_names(&self, title: &str, author: &str) {
        self.imp().names.replace((title.into(), author.into()));
        self.queue_draw();
    }

    pub fn set_texture(&self, texture: &gdk::Texture) {
        self.imp().texture.replace(Some(texture.clone()));
        self.queue_draw();
    }

    pub fn set_book(&self, book: &Book) {
        let i = self.imp();
        i.names.replace((book.title.clone(), book.author.clone()));
        let path = book.cover_path.clone().filter(|p| !p.is_empty());
        let texture = path.as_deref().and_then(|p| ready(p, i.load_size.get()));
        i.loading.set(path.is_some() && texture.is_none());
        i.texture.replace(texture);
        i.path.replace(path.clone());
        if let Some(path) = path.filter(|_| i.loading.get()) {
            let me = self.downgrade();
            load(&path.clone(), i.load_size.get(), move |texture| {
                if let Some(me) = me.upgrade()
                    && *me.imp().path.borrow() == Some(path)
                {
                    me.imp().texture.replace(texture);
                    me.imp().loading.set(false);
                    me.queue_draw();
                }
            });
        }
        self.queue_draw();
    }
}
