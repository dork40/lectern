"""The TV gets the new cover when the one of the playing book changes. The test reads the pipes in
OwnTone's place."""
import base64
import os
import re
import time

import pytest

pytest.importorskip("fcntl", reason="AirPlay goes through OwnTone, which is Linux only")
from test_replaced_cover import BLUE, RED, load, paint, scanned, textures, ui  # noqa: E402,F401 - fixtures

from gi.repository import GdkPixbuf, GLib, GObject  # noqa: E402

from lectern import airplay  # noqa: E402
from lectern.models import Book, Chapter  # noqa: E402

SPACING = 0.3


class Player(GObject.Object):
    __gsignals__ = {n: (GObject.SignalFlags.RUN_FIRST, None, ()) for n in ("book-changed", "chapter-changed")}
    chapter = None


def color(jpeg, tmp_path):
    f = tmp_path / "seen.jpg"
    f.write_bytes(jpeg)
    r, _g, b = GdkPixbuf.Pixbuf.new_from_file(str(f)).get_pixels()[:3]
    return RED if r > b else BLUE


class TV:
    """What came through the pipe: a list of (title, colour of the picture or None)."""

    def __init__(self, tmp_path):
        self.tmp_path = tmp_path
        self.owntone = airplay.OwnTone(tmp_path / "owntone")
        self.owntone.music.mkdir(parents=True)
        os.mkfifo(self.owntone.fifo)
        os.mkfifo(self.owntone.metadata_fifo)
        self.owntone.running = lambda: True
        self.owntone.call = lambda *_a, **_k: None
        self.fd = os.open(self.owntone.metadata_fifo, os.O_RDONLY | os.O_NONBLOCK)
        self.queued = b""
        self.when = []

    def watch(self, titles=0, more=1.2):
        """Waits for so many titles, and then a while for any that are too many."""
        got = []
        late, end = time.monotonic() + 20, None
        while end is None or time.monotonic() < end:
            if end is None and len(got) >= titles:
                end = time.monotonic() + more
            assert time.monotonic() < late, f"only {got} came"
            GLib.MainContext.default().iteration(False)
            try:
                self.queued += os.read(self.fd, 1 << 20)
            except BlockingIOError:
                pass
            while (cut := self.queued.find(b"</item>")) >= 0:
                item, self.queued = self.queued[:cut], self.queued[cut + 7:]
                code = bytes.fromhex(re.search(rb"<code>(\w+)</code>", item)[1].decode())
                data = re.search(rb'base64">\s*(.*?)</data>', item, re.S)
                if code == b"minm":
                    got.append((base64.b64decode(data[1]).decode(), None))
                elif code == b"PICT":
                    got[-1] = (got[-1][0], color(base64.b64decode(data[1]), self.tmp_path))
                    self.when.append(time.monotonic())
            time.sleep(0.005)
        return got

    def pictures(self, titles):
        return [c for _t, c in self.watch(titles) if c]

    def beside(self):
        f = self.owntone.cover_file
        return color(f.read_bytes(), self.tmp_path) if f.exists() else None


@pytest.fixture
def tv(tmp_path, monkeypatch, textures):  # noqa: F811
    monkeypatch.setattr(airplay, "PICT_SPACING", SPACING)
    tv = TV(tmp_path)
    paint(tmp_path / "cover.png", RED, 1000)
    tv.player = Player()
    tv.player.book = Book(1, "/b.m4b", "file", "Winter", author="A", duration=100,
                          cover_path=str(tmp_path / "cover.png"),
                          chapters=[Chapter("One", 0, 50), Chapter("Two", 50, 100)])
    out = airplay.AirPlayOutput("TV", "00:00:00:00:00:01", tv.owntone)
    out.attach(tv.player)
    assert tv.pictures(2) == [RED] and tv.beside() == RED
    yield tv
    out.stop()
    os.close(tv.fd)


def test_another_cover_is_picked(tv, tmp_path):
    paint(tmp_path / "other.png", BLUE, 1000)
    tv.player.book.cover_path = str(tmp_path / "other.png")
    tv.player.emit("book-changed")
    got = tv.watch(2)
    # the text comes once more after the picture: OwnTone tells the TV about a cover only then
    assert [c for _t, c in got] == [BLUE, None]
    assert tv.beside() == BLUE


def test_the_image_is_replaced(tv, tmp_path, textures, scanned):  # noqa: F811
    image = tmp_path / "cover.png"
    load(textures, image)
    paint(image, BLUE, 2000)
    for name in scanned(tv.player.book):
        if name == "book-changed":
            tv.player.emit(name)
    assert tv.pictures(2) == [BLUE]
    assert tv.beside() == BLUE


def test_two_changes_in_a_row_keep_their_distance(tv, tmp_path, monkeypatch):
    monkeypatch.setattr(airplay, "PICT_SPACING", 1.2)
    paint(tmp_path / "other.png", BLUE, 1000)
    for name, titles in (("other.png", 1), ("cover.png", 2)):
        tv.player.book.cover_path = str(tmp_path / name)
        tv.player.emit("book-changed")
        tv.watch(titles, more=0)
    first, second = tv.when[-2:]
    assert len(tv.when) == 3 and second - first > 1.0
    assert tv.beside() == RED


def test_the_cover_is_taken_away(tv):
    tv.player.book.cover_path = None
    tv.player.emit("book-changed")
    assert tv.pictures(2) == []
    assert tv.beside() is None


def test_the_same_cover_is_not_sent_again(tv):
    tv.player.chapter = tv.player.book.chapters[1]
    tv.player.emit("chapter-changed")
    tv.player.emit("book-changed")
    assert tv.watch(1) == [("Two", None)]
