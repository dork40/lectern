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


def fake(mapped):
    player = types.SimpleNamespace(book=object(), duration=100.0, position=10.0, rate=1.0)
    return types.SimpleNamespace(app=types.SimpleNamespace(player=player), progress=Spy(),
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
