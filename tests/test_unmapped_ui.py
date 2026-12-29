"""Position ticks (4x/s) must not touch hidden Now Playing / MiniPlayer widgets."""
import types
import pytest

np = pytest.importorskip("lectern.ui.nowplaying")


class Spy:
    def __init__(self):
        self.calls = 0

    def __getattr__(self, _name):
        def f(*_a, **_k):
            self.calls += 1
            return self
        return f


class Bar(Spy):
    """A progress bar 1000 pixels wide that counts how often it is drawn again."""

    def __init__(self, fraction=0.0, width=1000):
        super().__init__()
        self.get_fraction = lambda: self.fraction
        self.get_width = lambda: width
        self.get_scale_factor = lambda: 1
        self.fraction = fraction

    def set_fraction(self, fraction):
        self.fraction = fraction
        self.calls += 1


def fake(mapped):
    player = types.SimpleNamespace(book=object(), duration=100.0, position=10.0, rate=1.0)
    return types.SimpleNamespace(app=types.SimpleNamespace(player=player), progress=Bar(),
                                 get_mapped=lambda: mapped)


def test_miniplayer_skips_ticks_while_unmapped():
    w = fake(False)
    np.MiniPlayer._sync_pos(w, 50.0)
    assert w.progress.calls == 0


def test_miniplayer_updates_when_mapped_or_forced():
    w = fake(True)
    np.MiniPlayer._sync_pos(w, 50.0)
    assert w.progress.calls == 1
    w = fake(False)
    np.MiniPlayer._sync_pos(w, 50.0, force=True)   # map handler / book change
    assert w.progress.calls == 1


def test_nowplaying_skips_ticks_while_unmapped():
    w = fake(False)
    w._scrubbing = False
    w.scale = Spy()
    w._bounds = lambda: (_ for _ in ()).throw(AssertionError("should not compute"))
    np.NowPlayingView._sync_position(w, 50.0)
    assert w.scale.calls == 0


class Surf:
    def __init__(self, state):
        self.state = state

    def get_state(self):
        return self.state


def onscreen_fake(mapped, state):
    root = types.SimpleNamespace(get_surface=lambda: Surf(state))
    return types.SimpleNamespace(get_mapped=lambda: mapped, get_root=lambda: root)


def test_on_screen_respects_suspended_and_minimized():
    Gdk = np.Gdk
    assert np.on_screen(onscreen_fake(True, 0))
    assert not np.on_screen(onscreen_fake(False, 0))
    for name in ("SUSPENDED", "MINIMIZED"):
        st = getattr(Gdk.ToplevelState, name, None)
        if st is not None:
            assert not np.on_screen(onscreen_fake(True, int(st)))
    st = int(Gdk.ToplevelState.FOCUSED)
    assert np.on_screen(onscreen_fake(True, st))


def test_on_screen_without_surface():
    w = types.SimpleNamespace(get_mapped=lambda: True, get_root=lambda: None)
    assert np.on_screen(w)


@pytest.fixture(autouse=True)
def _fixed_time_left(monkeypatch):
    dp = pytest.importorskip("lectern.ui.detail")
    monkeypatch.setattr(dp, "time_left_text", lambda _b: "1h left")


def detail_fake(mapped):
    dp = pytest.importorskip("lectern.ui.detail")
    book = types.SimpleNamespace(position=0.0, progress=0.5)
    w = types.SimpleNamespace(book=book, progress=Bar(), left_label=Spy(), _is_current=lambda: True,
                              get_mapped=lambda: mapped, get_root=lambda: None)
    w._sync_progress = lambda *a: dp.BookDetailPage._sync_progress(w, *a)
    return dp, w


def test_detail_page_skips_redraw_while_hidden_but_tracks_position():
    dp, w = detail_fake(False)
    dp.BookDetailPage._on_position(w, None, 42.0)
    assert w.book.position == 42.0
    assert w.progress.calls == 0 and w.left_label.calls == 0


def test_detail_page_redraws_when_on_screen():
    dp, w = detail_fake(True)
    dp.BookDetailPage._on_position(w, None, 42.0)
    assert w.progress.calls == 1 and w.left_label.calls == 1


def library_fake(mapped, position=0.0):
    lib = pytest.importorskip("lectern.ui.library")
    book = types.SimpleNamespace(id=1, position=position)
    player = types.SimpleNamespace(book=book, position=0.0)
    updated = []
    w = types.SimpleNamespace(books=[types.SimpleNamespace(id=1, position=position)], _widgets={1: object()},
                              app=types.SimpleNamespace(player=player), _update_book=updated.append,
                              get_mapped=lambda: mapped, get_root=lambda: None)
    w._on_position = lambda *a: lib.LibraryPage._on_position(w, *a)
    return lib, w, updated


def test_library_grid_skips_ticks_while_hidden():
    lib, w, updated = library_fake(False)
    lib.LibraryPage._on_position(w, w.app.player, 60.0)
    assert updated == [] and w.books[0].position == 0.0


def test_library_grid_resyncs_on_map():
    lib, w, updated = library_fake(True)
    w.app.player.position = 60.0
    lib.LibraryPage._sync_progress(w)
    assert len(updated) == 1 and w.books[0].position == 60.0
    lib.LibraryPage._on_position(w, w.app.player, 62.0)   # small drift still gated
    assert len(updated) == 1
