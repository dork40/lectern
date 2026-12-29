"""Playing a long book: a tick that changes nothing you can see must not draw the window again."""
import types

import pytest

np = pytest.importorskip("lectern.ui.nowplaying")
from lectern.ui.widgets import move_bar  # noqa: E402
from test_unmapped_ui import Bar  # noqa: E402

HOURS = 3600.0


def ticks(seconds, start=0.0):
    return [start + i / 4 for i in range(1, int(seconds * 4) + 1)]


def test_bar_moves_pixel_by_pixel():
    bar = Bar(0.5)
    for pos in ticks(180, 5 * HOURS):            # 10 hours on 1000 pixels: 36 s for each
        move_bar(bar, pos / (10 * HOURS))
    assert bar.calls == 5
    sharp = Bar(0.5)
    sharp.get_scale_factor = lambda: 2
    move_bar(sharp, 0.5006)
    assert sharp.calls == 1


def test_bar_without_a_size_yet_is_always_set():
    bar = Bar(0.0, width=0)
    move_bar(bar, 0.2)
    assert bar.fraction == 0.2


class Label:
    def __init__(self):
        self.text = ""

    def get_label(self):
        return self.text

    def set_label(self, text):
        self.text = text


class Slider:
    """Gtk.Scale and its adjustment in one, 800 pixels wide."""

    def __init__(self):
        self.value, self.lower, self.upper, self.calls = 0.0, 0.0, 1.0, 0

    def configure(self, value, lower, upper, *_rest):
        self.value, self.lower, self.upper = value, lower, upper
        self.calls += 1

    get_adjustment = lambda self: self            # noqa: E731
    get_value = lambda self: self.value           # noqa: E731
    get_lower = lambda self: self.lower           # noqa: E731
    get_upper = lambda self: self.upper           # noqa: E731
    get_width = lambda self: 800                  # noqa: E731
    get_scale_factor = lambda self: 1             # noqa: E731


def view(duration):
    player = types.SimpleNamespace(book=object(), duration=duration, rate=1.0)
    w = types.SimpleNamespace(app=types.SimpleNamespace(player=player), scale=Slider(), elapsed=Label(),
                              remaining=Label(), book_left=Label(), _scrubbing=False, bounds=(0.0, duration),
                              get_mapped=lambda: True, get_root=lambda: None, _times=np.NowPlayingView._times)
    w._bounds = lambda: w.bounds
    for name in ("_sync_position", "_set_time_labels"):
        setattr(w, name, getattr(np.NowPlayingView, name).__get__(w))
    return w


def test_now_playing_still_shows_every_second():
    w, plain = view(10 * HOURS), view(10 * HOURS)
    for pos in ticks(60):
        np.NowPlayingView._on_position(w, pos)
        plain._sync_position(pos)
        assert (w.elapsed.text, w.remaining.text, w.book_left.text) == \
               (plain.elapsed.text, plain.remaining.text, plain.book_left.text)
        assert abs(w.scale.value - pos) < 1
    assert plain.scale.calls == 240 and w.scale.calls <= 121


def test_now_playing_short_chapter_stays_smooth():
    w = view(60.0)                                # 800 pixels in a minute: every tick moves the slider
    for pos in ticks(30):
        np.NowPlayingView._on_position(w, pos)
    assert w.scale.calls == 120


def test_now_playing_follows_a_new_chapter():
    w = view(10 * HOURS)
    np.NowPlayingView._on_position(w, 100.0)
    w.bounds = (100.0, 4000.0)
    np.NowPlayingView._on_position(w, 100.0)
    assert (w.scale.lower, w.scale.upper) == (100.0, 4000.0)
