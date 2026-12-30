"""The "Play On" menu loads the network libraries when it is opened first. On a new Windows that took ten
seconds, and the window stood still."""
import time

from gi.repository import GLib

from lectern import cast


def spin(until, seconds=5):
    end = time.monotonic() + seconds
    while not until() and time.monotonic() < end:
        GLib.MainContext.default().iteration(False)
        time.sleep(0.01)
    return until()


def manager(monkeypatch, load):
    m = cast.CastManager()
    m.chromecast = False
    looked = []
    monkeypatch.setattr(m, "_load", lambda: load(m))
    monkeypatch.setattr(m, "_scan_others", lambda: looked.append(1))
    return m, looked


def test_the_window_does_not_wait(monkeypatch):
    def slow(m):
        time.sleep(0.4)
        m.zconf = object()
    m, looked = manager(monkeypatch, slow)
    start = time.monotonic()
    m.discover()
    m.discover()        # opened again meanwhile
    assert time.monotonic() - start < 0.2
    assert m.scanning and not looked
    assert spin(lambda: looked) and looked == [1]
    GLib.source_remove(m._stop_id)


def test_no_network(monkeypatch):
    def fails(_m):
        raise OSError("no network")
    m, looked = manager(monkeypatch, fails)
    said = []
    m.connect("failed", lambda _m, text: said.append(text))
    m.discover()
    assert spin(lambda: said) and "no network" in said[0]
    assert not m.scanning and not looked
