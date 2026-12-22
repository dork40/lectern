"""The clip-on reading light as widgets: over a cover, and over an open book on empty pages."""
from gi.repository import Adw, GObject, Graphene, Gtk

from . import art
from .cover import CoverImage


class LampColours(GObject.Object):
    """Shade, metal and light for the current theme; "changed" when it is switched."""

    __gsignals__ = {"changed": (GObject.SignalFlags.RUN_FIRST, None, ())}

    def __init__(self):
        super().__init__()
        self.palette = None
        self.shade = art.rgb("#F08A6C")
        self.metal = art.rgb("#C3B2C4")
        self.light = art.rgb("#F7C85A")
        self.background = None       # None: the desktop's own window colour

    def set_palette(self, palette):
        self.palette = palette
        if palette is None:
            manager = Adw.StyleManager.get_default()
            if hasattr(manager, "get_accent_color_rgba"):
                c = manager.get_accent_color_rgba()
                self.shade = (c.red, c.green, c.blue)
            self.metal = art.rgb("#B4B4BA" if manager.get_dark() else "#77777F")
            self.light = art.rgb("#FFD98A")
            self.background = None
        else:
            self.shade = art.rgb(palette.shade or palette.accent)
            self.metal = art.rgb(palette.muted)
            self.light = art.rgb(palette.glow)
            self.background = art.rgb(palette.bg)
        self.emit("changed")


LAMP = LampColours()


def lamp_glow(playing, timer_remaining=None):
    """How bright the light is: off when paused, on while playing, dimming over a sleep timer's last ten minutes."""
    if not playing:
        return 0.0
    if timer_remaining is None:
        return 1.0
    return round(0.25 + 0.75 * min(1.0, max(0.0, timer_remaining) / 600), 2)


class _LampArt(Gtk.Widget):
    """Draws the lamp and its light. Redraws only when the brightness, size or theme changes."""

    def __init__(self, size, radius=12, book=False):
        super().__init__(can_target=False, accessible_role=Gtk.AccessibleRole.PRESENTATION, css_classes=["lamp"])
        self.size, self.radius, self.book = size, radius, book
        self.glow = 0.0
        self._handler = 0
        self.connect("map", self._on_map)
        self.connect("unmap", self._on_unmap)

    def _on_map(self, _w):
        if not self._handler:
            self._handler = LAMP.connect("changed", lambda *_: self.queue_draw())
        self.queue_draw()

    def _on_unmap(self, _w):
        if self._handler:
            LAMP.disconnect(self._handler)
            self._handler = 0

    def set_glow(self, glow):
        if abs(glow - self.glow) > 0.004:
            self.glow = glow
            self.queue_draw()

    def do_measure(self, orientation, _for_size):
        n = self.size
        if orientation == Gtk.Orientation.VERTICAL:
            n = int(self.size * (0.74 if self.book else 1 + art.LAMP_ROOM))
        return n, n, -1, -1

    def do_snapshot(self, snapshot):
        w, h = self.get_width(), self.get_height()
        if w <= 0 or h <= 0:
            return
        if LAMP.palette is None:         # "System": the accent as the desktop's own stylesheet sets it
            c = self.get_color()
            LAMP.shade = (c.red, c.green, c.blue)
        # the halo may spill a little past the edges
        cr = snapshot.append_cairo(Graphene.Rect().init(-12, -12, w + 24, h + 24))
        s = self.size
        cr.translate((w - s) / 2, 0)
        if self.book:
            page = art.rgb("#FBF3E4")
            lit = 0.80 + 0.20 * self.glow
            art.draw_open_book(cr, s * 0.04, s * 0.30, s * 0.92, tuple(c * lit for c in page),
                               art.mix(LAMP.shade, (0, 0, 0), 0.35), art.rgb("#8A6A70"))
        art.draw_lamp(cr, s, self.glow, LAMP.shade, LAMP.metal, LAMP.light, self.radius, cover=not self.book)


class LampCover(Gtk.Overlay):
    """A cover with the reading light clipped to it."""

    def __init__(self, size, load_size=None):
        super().__init__(halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER)
        self.cover = CoverImage(size, css="large", load_size=load_size)
        self.set_child(self.cover)
        self.art = _LampArt(size)
        self.add_overlay(self.art)
        self._anim = None
        self.set_size(size)

    def set_size(self, size):
        self.cover.set_size(size)
        self.cover.set_margin_top(int(size * art.LAMP_ROOM))
        self.art.size = size
        self.art.queue_resize()

    def set_book(self, book):
        self.cover.set_book(book)

    def set_glow(self, glow):
        """Fade to a brightness (at once when hidden or when animations are off)."""
        if self._anim is not None:
            self._anim.pause()
            self._anim = None
        if not self.get_mapped() or abs(glow - self.art.glow) < 0.1:
            self.art.set_glow(glow)
            return
        self._anim = Adw.TimedAnimation.new(self, self.art.glow, glow, 380,
                                            Adw.CallbackAnimationTarget.new(self.art.set_glow))
        self._anim.play()


class EmptyState(Gtk.ScrolledWindow):
    """The lamp over an open book, a heading, a sentence and buttons."""

    def __init__(self, title, description="", child=None, lit=True, size=250):
        super().__init__(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, valign=Gtk.Align.CENTER,
                      halign=Gtk.Align.CENTER, margin_top=24, margin_bottom=32, margin_start=24, margin_end=24)
        self.art = _LampArt(size, book=True)
        self.art.glow = 1.0 if lit else 0.0
        self.art.set_halign(Gtk.Align.CENTER)
        self.art.set_margin_bottom(16)
        box.append(self.art)
        self.title = Gtk.Label(label=title, wrap=True, justify=Gtk.Justification.CENTER, css_classes=["empty-title"])
        box.append(self.title)
        self.description = Gtk.Label(label=description, wrap=True, justify=Gtk.Justification.CENTER,
                                     max_width_chars=46, css_classes=["dim-label"], visible=bool(description))
        box.append(self.description)
        if child is not None:
            child.set_margin_top(16)
            child.set_halign(Gtk.Align.CENTER)
            box.append(child)
        self.set_child(box)

    def set_description(self, text):
        self.description.set_label(text)
        self.description.set_visible(bool(text))
