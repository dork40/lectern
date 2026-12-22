"""The drawn parts and small decisions of the redesign: readable, repeatable, cheap."""
import datetime as dt

import cairo
import pytest

from lectern import themes
from lectern.db import DEFAULT_SETTINGS
from lectern.ui import art
from lectern.util import format_clock

contents = pytest.importorskip("lectern.ui.contents")
lamp = pytest.importorskip("lectern.ui.lamp")
library = pytest.importorskip("lectern.ui.library")


def surface(size=120):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    return s, cairo.Context(s)


def test_every_scene_paints_and_repeats():
    for title in (f"Book {i}" for i in range(60)):
        pictures = []
        for _ in range(2):
            s, cr = surface()
            art.draw_scene(cr, 120, 120, title, "Someone")
            pictures.append(bytes(s.get_data()))
        assert pictures[0] == pictures[1]
        assert len({pictures[0][i:i + 4] for i in range(0, len(pictures[0]), 4)}) > 3
    assert len({art.scene_for(f"Book {i}", "")[0] for i in range(60)}) == len(art.SCENES)


def test_titles_read_on_every_sky():
    for ink in art.INKS:
        assert art.contrast(ink.sky, ink.text) >= 4.5


@pytest.mark.parametrize("p", [themes.EVENING, themes.MORNING, *themes.PALETTES], ids=lambda p: p.id + str(p.light))
def test_theme_contrast(p):
    for ground in (p.bg, p.surface, p.surface2):
        assert art.contrast(art.rgb(p.text), art.rgb(ground)) >= 7
        assert art.contrast(art.rgb(p.muted), art.rgb(ground)) >= 4.5
    assert art.contrast(art.rgb(p.accent), art.rgb(p.on_accent)) >= 4.5


def test_lamplight_is_the_default_and_follows_light_and_dark():
    assert DEFAULT_SETTINGS["theme"] == themes.DEFAULT
    assert not themes.by_id(themes.DEFAULT, dark=True).light and themes.by_id(themes.DEFAULT, dark=False).light
    assert themes.by_id("system", dark=False) is None
    assert "--lamp-glow: #F7C85A;" in themes.css_for(themes.EVENING)


def test_lamp_shows_playback_and_the_sleep_timer():
    assert lamp.lamp_glow(False) == 0 and lamp.lamp_glow(False, 900) == 0
    assert lamp.lamp_glow(True) == 1 and lamp.lamp_glow(True, 1800) == 1
    levels = [lamp.lamp_glow(True, left) for left in (600, 400, 200, 0)]
    assert levels == sorted(levels, reverse=True) and levels[-1] == 0.25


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
