"""Empty states: a small fan of drawn covers over a line of help and what to do next."""
import math

from gi.repository import Gtk

from . import art

FAN = ((-13, -0.62, "Paper Harbour"), (13, 0.62, "Winter Orchard"), (0, 0, "Quiet Orchard"))


def _rounded(cr, x, y, w, h, r):
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 1.5 * math.pi)
    cr.close_path()


class CoverFan(Gtk.DrawingArea):
    def __init__(self, size=104):
        super().__init__(content_width=int(size * 2.7), content_height=int(size * 1.34), halign=Gtk.Align.CENTER,
                         can_target=False)
        self.size = size
        self.set_draw_func(self._draw)

    def _draw(self, _area, cr, w, h):
        for angle, shift, title in FAN:
            s = self.size if not angle else self.size * 0.86
            cr.save()
            cr.translate(w / 2 + shift * self.size, h / 2 + (self.size * 0.08 if angle else 0))
            cr.rotate(math.radians(angle))
            for grow, alpha in ((5, 0.10), (3, 0.14), (1, 0.20)):       # soft edge, so they lie on each other
                _rounded(cr, -s / 2 - grow, -s / 2 - grow + 3, s + 2 * grow, s + 2 * grow, 10 + grow)
                cr.set_source_rgba(0, 0, 0, alpha)
                cr.fill()
            _rounded(cr, -s / 2, -s / 2, s, s, 10)
            cr.clip()
            cr.translate(-s / 2, -s / 2)
            art.draw_scene(cr, s, s, title, "")
            if angle:
                cr.set_source_rgba(0, 0, 0, 0.28)
                cr.paint()
            cr.restore()


class EmptyState(Gtk.ScrolledWindow):
    def __init__(self, title, text="", child=None, size=104):
        super().__init__(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, valign=Gtk.Align.CENTER, margin_top=12,
                      margin_bottom=24, margin_start=24, margin_end=24)
        box.append(CoverFan(size))
        box.append(Gtk.Label(label=title, wrap=True, justify=Gtk.Justification.CENTER, css_classes=["empty-title"],
                             margin_top=12))
        self.text = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, max_width_chars=52,
                              css_classes=["empty-text"])
        box.append(self.text)
        self.set_description(text)
        if child is not None:
            child.set_margin_top(14)
            box.append(child)
        self.set_child(box)

    def set_description(self, text):
        self.text.set_label(text)
        self.text.set_visible(bool(text))
