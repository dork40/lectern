"""The parts in lectern/win, on a real Windows (skipped elsewhere)."""
import sys
import time

import pytest

if sys.platform != "win32":
    pytest.skip("Windows only", allow_module_level=True)

from gi.repository import GLib, GObject  # noqa: E402

from lectern.win import media, power, shell, tls, watch  # noqa: E402


def spin(until, seconds=5):
    ctx, end = GLib.MainContext.default(), time.monotonic() + seconds
    while not until() and time.monotonic() < end:
        ctx.iteration(False)
        time.sleep(0.01)
    return until()


@pytest.fixture
def window():
    calls = []
    w = shell.ShellWindow(lambda p: calls.append(("open", p)), lambda: calls.append(("quit",)),
                          lambda: calls.append(("save",)), name="Lectern-test")
    w.calls = calls
    yield w
    w.close()


def test_second_start_hands_over_files(window, tmp_path):
    first, second = shell.SingleInstance("Lectern-test"), shell.SingleInstance("Lectern-test")
    assert first.acquire()
    names = [str(tmp_path / "Zoë Łukasz 夜.m4b"), str(tmp_path / "with space.mp3")]
    assert second.hand_over(names)
    assert spin(lambda: window.calls)
    assert window.calls == [("open", names)]
    first.release()


def test_hand_over_without_a_window():
    assert not shell.SingleInstance("Lectern-nobody").hand_over([])


def test_garbage_from_another_program_is_ignored():
    assert shell.decode_paths(b"\xff\x00 no json") == []
    assert shell.decode_paths(b'{"a": 1}') == []
    assert shell.decode_paths(b'["C:/a.mp3", 5]') == ["C:/a.mp3"]


def test_session_end_saves_at_once(window):
    shell.user32.SendMessageW(window.hwnd, shell.WM_QUERYENDSESSION, 0, 0)
    assert window.calls == [("save",)]


def test_close_message_quits(window):
    shell.user32.SendMessageW(window.hwnd, shell.WM_CLOSE, 0, 0)
    assert spin(lambda: ("quit",) in window.calls)


def test_tree_watch_sees_changes_and_lets_folders_be_renamed(tmp_path):
    (tmp_path / "Zoë" / "Book").mkdir(parents=True)
    seen = []
    w = watch.TreeWatch(str(tmp_path), seen.append)
    try:
        time.sleep(0.2)
        (tmp_path / "Zoë" / "Book" / "1.mp3").write_bytes(b"x")
        assert spin(lambda: any(p.endswith("1.mp3") for p in seen))
        (tmp_path / "Zoë").rename(tmp_path / "Łukasz")      # refused if a folder below was held open
        assert spin(lambda: any("Łukasz" in p for p in seen))
        seen.clear()
        (tmp_path / ".hidden").mkdir()
        time.sleep(0.3)
        assert not seen
    finally:
        w.cancel()
    assert not w._thread.is_alive()


def test_watcher_signals_once(tmp_path):
    from lectern.scanner import LibraryWatcher
    watcher = LibraryWatcher()
    watcher.DEBOUNCE_MS = 200
    hits = []
    watcher.connect("changed", lambda *_: hits.append(1))
    watcher.watch([str(tmp_path)])
    time.sleep(0.2)
    for i in range(5):
        (tmp_path / f"{i}.mp3").write_bytes(b"x")
    assert spin(lambda: hits)
    watcher.watch([])
    assert hits == [1]


def test_sleep_inhibitor():
    inh = power.SleepInhibitor()
    inh.set(True)
    # the previous state comes back: "stay awake" was really set
    assert power.kernel32.SetThreadExecutionState(power.ES_CONTINUOUS | power.ES_SYSTEM_REQUIRED) & 1
    inh.set(False)
    assert not power.kernel32.SetThreadExecutionState(power.ES_CONTINUOUS) & 1


def test_https_works_on_a_new_computer():
    """Windows itself starts with a few root certificates only and fetches others when it needs them."""
    names = {dict(x[0] for x in c["subject"]).get("commonName") for c in tls.context().get_ca_certs()}
    assert {"ISRG Root X1", "GTS Root R1", "DigiCert Global Root G2"} <= names


def test_a_window_behind_others_blinks(window):
    assert not shell.call_attention(None)
    assert shell.call_attention(window.hwnd)        # hidden, so never the one in front


def test_screen_counts_as_off_until_input(monkeypatch):
    monkeypatch.setattr(power, "modern_standby", lambda: False)
    ticks = [100]
    monkeypatch.setattr(power, "last_input", lambda: ticks[0])
    sent = []
    monkeypatch.setattr(power.user32, "PostMessageW", lambda *a: sent.append(a), raising=False)
    screen = power.WindowsScreen()
    screen.off()
    assert sent and screen.is_off()
    ticks[0] = 200
    assert not screen.is_off()


class FakeBook:
    title, author, cover_path = "Straße nach Süden", "Zoë Łukasz 🦉", None
    chapters = []


class FakePlayer(GObject.Object):
    __gsignals__ = {n: (GObject.SignalFlags.RUN_FIRST, None, ()) for n in ("state-changed", "book-changed", "chapter-changed")}
    book = playing = chapter = None
    chapter_index = 0

    def play(self):
        self.pressed = "play"


def test_media_controls(window):
    player = FakePlayer()
    mc = media.MediaControls(None, player, window.hwnd)
    if not mc.available:
        pytest.skip("this Windows has no media controls")
    player.book, player.playing = FakeBook(), True
    player.emit("book-changed")
    assert mc._smtc.get(6, media.ctypes.c_int) == media.PLAYING
    assert mc._smtc.get(10, media.ctypes.c_ubyte) == 1
    player.playing = False
    player.emit("state-changed")
    assert mc._smtc.get(6, media.ctypes.c_int) == media.PAUSED
    mc._pressed(media.PLAY)
    assert player.pressed == "play"
    mc.close()
