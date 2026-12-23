"""Covers that fit their place, plain covers for books without art, and the skip buttons' numbers."""
import cairo
import pytest

cover = pytest.importorskip("lectern.ui.cover")
library = pytest.importorskip("lectern.ui.library")
widgets = pytest.importorskip("lectern.ui.widgets")
from gi.repository import Gdk, Gtk  # noqa: E402

H, V = Gtk.Orientation.HORIZONTAL, Gtk.Orientation.VERTICAL


@pytest.fixture
def display(monkeypatch):
    if Gdk.Display.get_default() is None:
        pytest.skip("needs a display")
    monkeypatch.setattr(cover, "_scale", 1)


def picture(title, size=160):
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    cover.draw_placeholder(cairo.Context(surface), size, size, title, "Someone")
    return bytes(surface.get_data())


def test_fixed_cover(display):
    c = cover.CoverImage(48)
    assert c.do_measure(H, -1)[:2] == c.do_measure(V, -1)[:2] == (48, 48)


def test_player_cover_gives_up_its_height_and_stays_square(display):
    c = cover.CoverImage(300, min_size=96)
    assert c.do_measure(V, -1)[:2] == (96, 300)
    assert c.do_measure(H, 180)[:2] == (180, 180)
    assert c.do_measure(H, 700)[:2] == (300, 300)       # never larger than asked for


def test_grid_cover_fills_its_column_and_stays_square(display):
    c = cover.CoverImage(152, fluid=True)
    assert c.do_measure(H, -1)[1] == 152
    assert c.do_measure(V, 171)[:2] == (171, 171)


def test_plain_cover_is_stable_per_book():
    titles = [f"Book {i}" for i in range(20)]
    assert all(picture(t) == picture(t) for t in titles[:4])
    assert len({cover.placeholder_color(t, "") for t in titles}) > 12


@pytest.mark.parametrize("title", ["", "?", "One", "A Very Long Title That Goes On and On " * 4, "Unreasonable" * 6])
@pytest.mark.parametrize("size", [44, 104, 300])
def test_plain_cover_draws_any_title(title, size):
    assert any(picture(title, size))


def test_white_text_reads_on_every_plain_cover():
    def lum(rgb):
        r, g, b = (v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4 for v in rgb)
        return 0.2126 * r + 0.7152 * g + 0.0722 * b
    for i in range(400):
        assert 1.05 / (lum(cover.placeholder_color(f"Book {i}", "")) + 0.05) >= 4.5


class FakeApp:
    def __init__(self, seconds):
        self.seconds = seconds

    def setting(self, _key):
        return self.seconds


@pytest.mark.parametrize("seconds,text,small", [
    (15, "15", False), (60, "1m", False), (300, "5m", False), (105, "105", True)])
def test_skip_button_number(display, seconds, text, small):
    b = widgets.SkipButton(FakeApp(seconds), forward=True)
    assert b.number.get_label() == text
    assert b.number.has_css_class("long") is small


def test_tiles_are_reused_for_both_window_widths():
    assert len(library.TILE_SIZES) == 2 and library.TILE_SIZES[0] < library.TILE_SIZES[1]
