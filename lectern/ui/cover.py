"""Cover art widgets: async texture loading, generated placeholders, palette extraction."""
import colorsys
import hashlib
import logging
import math
import os
from concurrent.futures import ThreadPoolExecutor

from gi.repository import GdkPixbuf, Gdk, GLib, Graphene, Gsk, Gtk, Pango, PangoCairo

from ..const import THUMB_CACHE
from . import art

log = logging.getLogger(__name__)
_scale = None


def display_scale():
    """Largest monitor scale (fractional scales rounded up), so covers stay crisp."""
    global _scale
    if _scale is None:
        _scale = 1
        display = Gdk.Display.get_default()
        if display is not None:
            monitors = display.get_monitors()
            for i in range(monitors.get_n_items()):
                m = monitors.get_item(i)
                scale = m.get_scale() if hasattr(m, "get_scale") else m.get_scale_factor()
                _scale = max(_scale, math.ceil(scale))
    return _scale


def _thumbnail(path, size):
    """Scaled pixbuf for a cover, via a disk cache (decoding a 3000 px cover every launch is slow)."""
    try:
        mtime = os.path.getmtime(path)
    except OSError:
        raise GLib.Error("cover file missing")
    key = hashlib.sha1(f"{path}|{mtime}|{size}".encode()).hexdigest()
    cached = THUMB_CACHE / f"{key}.png"
    if cached.exists():
        return GdkPixbuf.Pixbuf.new_from_file(str(cached))
    pb = GdkPixbuf.Pixbuf.new_from_file_at_scale(path, size, size, True)
    try:
        THUMB_CACHE.mkdir(parents=True, exist_ok=True)
        tmp = cached.with_suffix(".tmp")
        pb.savev(str(tmp), "png", ["compression"], ["3"])
        tmp.replace(cached)
    except (GLib.Error, OSError) as e:
        log.debug("cannot cache thumbnail: %s", e)
    return pb


def _pixbuf_to_texture(pb):
    fmt = Gdk.MemoryFormat.R8G8B8A8 if pb.get_has_alpha() else Gdk.MemoryFormat.R8G8B8
    return Gdk.MemoryTexture.new(pb.get_width(), pb.get_height(), fmt,
                                 pb.read_pixel_bytes(), pb.get_rowstride())


LIGHT = "light"          # instead of a size: the cover blurred beyond recognition, for backgrounds


def soft_light(pb):
    """The cover as a patch of light: shrunk to a few pixels and grown in steps, which blurs like a big Gaussian.

    Done once per cover on a worker thread, so a blurred background costs no more than any picture.
    """
    for size in (7, 18, 44, 110):
        pb = pb.scale_simple(size, size, GdkPixbuf.InterpType.BILINEAR)
    return pb


def dominant_color(pb):
    """Pick a pleasant accent colour from a pixbuf: the most saturated well-lit hue cluster."""
    small = pb.scale_simple(24, 24, GdkPixbuf.InterpType.BILINEAR)
    data = small.get_pixels()
    n = small.get_n_channels()
    stride = small.get_rowstride()
    buckets = {}
    total = [0.0, 0.0, 0.0, 0.0]
    for y in range(24):
        for x in range(24):
            i = y * stride + x * n
            r, g, b = data[i] / 255, data[i + 1] / 255, data[i + 2] / 255
            h, s, v = colorsys.rgb_to_hsv(r, g, b)
            total[0] += r
            total[1] += g
            total[2] += b
            total[3] += 1
            weight = s * s * (1 - abs(v - 0.6))
            if weight <= 0.02:
                continue
            key = int(h * 12) % 12
            acc = buckets.setdefault(key, [0.0, 0.0, 0.0, 0.0])
            acc[0] += r * weight
            acc[1] += g * weight
            acc[2] += b * weight
            acc[3] += weight
    if buckets:
        acc = max(buckets.values(), key=lambda a: a[3])
        if acc[3] > 1.5:
            return acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]
    return total[0] / total[3], total[1] / total[3], total[2] / total[3]


class TextureCache:
    """Loads scaled cover textures on a small thread pool, cached in memory."""

    def __init__(self):
        self._pool = ThreadPoolExecutor(max_workers=3, thread_name_prefix="covers")
        self._textures = {}   # (path, size) -> texture | None
        self._colors = {}     # path -> (r, g, b)
        self._waiting = {}    # (path, size) -> [callbacks]

    def lookup(self, path, size):
        return self._textures.get((path, size))

    def color(self, path):
        return self._colors.get(path)

    def invalidate(self, path):
        for key in [k for k in self._textures if k[0] == path]:
            del self._textures[key]
        self._colors.pop(path, None)

    def load(self, path, size, callback):
        """callback(texture_or_None) on the main loop (possibly immediately)."""
        key = (path, size)
        if key in self._textures:
            callback(self._textures[key])
            return
        if key in self._waiting:
            self._waiting[key].append(callback)
            return
        self._waiting[key] = [callback]
        self._pool.submit(self._work, path, size)

    def _work(self, path, size):
        texture = color = None
        try:
            pb = _thumbnail(path, 96 if size == LIGHT else size)
            texture = _pixbuf_to_texture(soft_light(pb) if size == LIGHT else pb)
            if path not in self._colors:
                color = dominant_color(pb)
        except (GLib.Error, ZeroDivisionError) as e:
            log.info("cannot load cover %s: %s", path, getattr(e, "message", e))

        def deliver():
            key = (path, size)
            self._textures[key] = texture
            if color:
                self._colors[path] = color
            for cb in self._waiting.pop(key, []):
                cb(texture)
            return False
        GLib.idle_add(deliver)


TEXTURES = TextureCache()


def book_color(path, title="", author=""):
    """The colour a book lends to what is around it; None until its cover has been read."""
    if path:
        return TEXTURES.color(path)
    return art.scene_for(title or "Untitled", author)[1].top


def tint(rgb, dark):
    """Derive a background tint from the cover colour that keeps text readable."""
    h, l, s = colorsys.rgb_to_hls(*rgb)
    if dark:
        l, s = min(l, 0.22), min(s, 0.55)
    else:
        l, s = max(l, 0.82), min(s, 0.45)
    return colorsys.hls_to_rgb(h, l, s)


def rgba(rgb, alpha=1.0):
    c = Gdk.RGBA()
    c.red, c.green, c.blue, c.alpha = *rgb, alpha
    return c


def color_stop(offset, color):
    stop = Gsk.ColorStop()
    stop.offset, stop.color = offset, color
    return stop


def _title_font(px):
    font = Pango.FontDescription.from_string("Sans Bold")
    font.set_absolute_size(px * Pango.SCALE)
    return font


def draw_placeholder(cr, width, height, title, author):
    """A small drawn scene, picked from the title, with the title set in its sky."""
    title = title or "Untitled"
    if width < 90:       # too small for words: only the picture, moved up into view
        cr.save()
        cr.translate(-width * 0.25, -height * 0.5)
        art.draw_scene(cr, width * 1.5, height * 1.5, title, author)
        cr.restore()
        return
    ink = art.draw_scene(cr, width, height, title, author)
    pad = width * 0.09
    room = height * 0.34                    # the scenes leave this much sky
    layout = PangoCairo.create_layout(cr)
    layout.set_width(int((width - 2 * pad) * Pango.SCALE))
    layout.set_wrap(Pango.WrapMode.WORD)
    layout.set_text(title, -1)
    for share in (0.125, 0.105, 0.09, 0.08):        # the largest size that fits
        layout.set_font_description(_title_font(max(8, width * share)))
        _, ext = layout.get_pixel_extents()
        if ext.height <= room and ext.width <= width - 2 * pad:
            break
    else:
        layout.set_wrap(Pango.WrapMode.WORD_CHAR)
        layout.set_ellipsize(Pango.EllipsizeMode.END)
        layout.set_height(int(room * Pango.SCALE))
    cr.move_to(pad, pad * 0.85)
    cr.set_source_rgba(*ink.text, 0.97)
    PangoCairo.show_layout(cr, layout)


class CoverImage(Gtk.Widget):
    """Square cover with rounded corners; a drawn scene when there is no art.

    fluid=True fills the width it is given and stays square; ``size`` is then its natural width.
    """

    RADII = {"small": 6, "hero": 12, "large": 18}

    def __init__(self, size=160, css="", load_size=None, fluid=False):
        super().__init__(halign=Gtk.Align.FILL if fluid else Gtk.Align.CENTER, valign=Gtk.Align.START,
                         css_classes=["cover"] + ([css] if css else []))
        self.size = size
        self.fluid = fluid
        self.load_size = (load_size or size) * display_scale()
        self.radius = self.RADII.get(css, 10)
        self._title = self._author = ""
        self._path = None
        self._missing = False
        self._texture = None

    def set_size(self, size):
        if size != self.size:
            self.size = size
            self.queue_resize()

    def do_get_request_mode(self):
        return Gtk.SizeRequestMode.HEIGHT_FOR_WIDTH if self.fluid else Gtk.SizeRequestMode.CONSTANT_SIZE

    def do_measure(self, orientation, for_size):
        if self.fluid:
            if orientation == Gtk.Orientation.HORIZONTAL:
                return min(110, self.size), self.size, -1, -1
            if for_size > 0:
                return for_size, for_size, -1, -1
        return self.size, self.size, -1, -1

    def set_book(self, book):
        self.set_cover(book.cover_path if book else None, book.title if book else "", book.author if book else "")

    def set_cover(self, path, title="", author=""):
        self._title, self._author = title, author
        self._path = path
        self._missing = False
        self._texture = TEXTURES.lookup(path, self.load_size) if path else None
        if path and self._texture is None:
            TEXTURES.load(path, self.load_size, lambda tex, p=path: self._loaded(p, tex))
        self.queue_draw()

    def set_texture(self, texture, title=""):
        """Show an already-decoded texture (e.g. a downloaded search thumbnail)."""
        self._path, self._title, self._texture = None, title, texture
        self.queue_draw()

    def _loaded(self, path, texture):
        if path == self._path:
            self._texture = texture
            self._missing = texture is None
            self.queue_draw()

    def do_snapshot(self, snapshot):
        w, h = self.get_width(), self.get_height()
        if w <= 0 or h <= 0:
            return
        rect = Graphene.Rect().init(0, 0, w, h)
        rounded = Gsk.RoundedRect()
        rounded.init_from_rect(rect, self.radius)
        snapshot.push_rounded_clip(rounded)
        tex = self._texture
        if tex is not None:
            tw, th = tex.get_width(), tex.get_height()
            scale = max(w / tw, h / th)
            dw, dh = tw * scale, th * scale
            bounds = Graphene.Rect().init((w - dw) / 2, (h - dh) / 2, dw, dh)
            snapshot.append_scaled_texture(tex, Gsk.ScalingFilter.TRILINEAR, bounds)
        elif self._path and not self._missing:       # art is on its way: a flat colour, not a whole scene
            sky = art.scene_for(self._title or "Untitled", self._author)[1].sky
            wait = Gdk.RGBA()
            wait.red, wait.green, wait.blue, wait.alpha = *sky, 1.0
            snapshot.append_color(wait, rect)
        else:
            cr = snapshot.append_cairo(rect)
            draw_placeholder(cr, w, h, self._title, self._author)
        snapshot.pop()
