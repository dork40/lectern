"""Drawn covers, the cover's light and the player's layouts."""
import datetime as dt

import cairo
import pytest

from lectern.ui import art
from lectern.util import format_clock

contents = pytest.importorskip("lectern.ui.contents")
cover = pytest.importorskip("lectern.ui.cover")
library = pytest.importorskip("lectern.ui.library")
np = pytest.importorskip("lectern.ui.nowplaying")


def picture(title, size=120):
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    art.draw_scene(cairo.Context(surface), size, size, title, "Someone")
    return bytes(surface.get_data())


def test_a_drawn_cover_is_always_the_same_and_differs_between_books():
    titles = [f"Book {i}" for i in range(60)]
    assert all(picture(t) == picture(t) for t in titles[:10])
    assert len({picture(t) for t in titles}) == len(titles)
    assert {art.scene_for(t, "")[0] for t in titles} == set(art.SCENES)


def test_titles_read_on_every_drawn_cover():
    for i in range(len(art.HUES)):
        ink = art.ink_for(i)
        assert art.contrast(ink.top, ink.text) >= 4.5 and art.contrast(ink.sky, ink.text) >= 4.5


def test_soft_light_blurs_a_hard_edge():
    pb = cover.GdkPixbuf.Pixbuf.new(cover.GdkPixbuf.Colorspace.RGB, False, 8, 96, 96)
    pb.fill(0x000000FF)
    pb.new_subpixbuf(48, 0, 48, 96).fill(0xFFFFFFFF)
    light = cover.soft_light(pb)
    row = light.get_pixels()[:light.get_width() * 3:3]
    assert row[0] < 40 and row[-1] > 215
    assert max(abs(a - b) for a, b in zip(row, row[1:])) < 16


def matching(width, height):
    """The layout the last matching breakpoint gives."""
    found = None
    for condition, arrangement, size in np.player_layouts():
        parts = [p.split(": ") for p in condition.split(" and ")]
        value = {"width": width, "height": height}
        if all(value[k[4:]] >= int(v[:-2]) if k.startswith("min") else value[k[4:]] <= int(v[:-2]) for k, v in parts):
            found = arrangement, size
    return found


@pytest.mark.parametrize("width,height,arrangement", [
    (760, 450, np.SIDE), (475, 281, np.SIDE), (1500, 500, np.SIDE), (400, 780, np.STACKED), (360, 340, np.STACKED),
    (900, 760, np.STACKED), (1100, 760, np.PANEL), (1500, 900, np.PANEL)])
def test_player_layout_for_window_size(width, height, arrangement):
    got, size = matching(width, height)
    assert got == arrangement
    if arrangement == np.SIDE:
        assert size < height - 60
    else:
        assert size < max(90, height - 380)          # the rest is for the title and the controls


def test_every_size_has_a_player_layout():
    assert all(matching(w, h) for w in range(320, 2600, 40) for h in range(280, 1500, 20))


def test_chapter_states():
    assert [contents.chapter_state(i, 1) for i in range(3)] == ["done", "current", "ahead"]
    assert contents.chapter_state(0, -1) == "ahead"
    assert contents.chapter_state(2, 3) == "done"       # finished book: everything heard


def test_clock_is_twelve_hour():
    if not dt.datetime(2026, 1, 1).strftime("%p"):
        pytest.skip("this locale has no AM/PM")
    assert format_clock(dt.datetime(2026, 1, 1, 0, 5)).startswith("12:05 ")
    assert format_clock(dt.datetime(2026, 1, 1, 23, 42)).startswith("11:42 ")


def test_each_filter_has_a_heading():
    assert set(library.HEADINGS) == {key for key, _label in library.FILTERS}
