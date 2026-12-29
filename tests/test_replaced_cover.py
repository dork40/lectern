"""A cover image replaced by another one with the same name shows without a restart."""
import os
import threading
import time
from types import SimpleNamespace

import pytest

ui = pytest.importorskip("lectern.ui.cover")
from gi.repository import GdkPixbuf, GLib  # noqa: E402

from lectern.app import Application  # noqa: E402

RED, BLUE = (200, 30, 30), (30, 30, 200)


def paint(path, rgb, when):
    pb = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 64, 64)
    pb.fill(rgb[0] << 24 | rgb[1] << 16 | rgb[2] << 8 | 255)
    pb.savev(str(path), "png", [], [])
    os.utime(path, (when, when))


def until(done):
    end = time.monotonic() + 10
    while not done():
        assert time.monotonic() < end, "nothing came"
        GLib.MainContext.default().iteration(False)
        time.sleep(0.002)


@pytest.fixture
def textures(tmp_path, monkeypatch):
    monkeypatch.setattr(ui, "THUMB_CACHE", tmp_path / "thumbs")
    cache = ui.TextureCache()
    monkeypatch.setattr(ui, "TEXTURES", cache)
    return cache


def load(textures, path, size=48):
    got = []
    textures.load(str(path), size, got.append)
    until(lambda: got)
    return got[0]


def color(textures, path):
    return tuple(round(c * 255) for c in textures.color(str(path)))


@pytest.fixture
def scanned():
    """What the app does after a scan; returns the signals it sent."""
    def run(playing=None):
        sent = []
        player = SimpleNamespace(book=playing, emit=sent.append)
        db = SimpleNamespace(folders=lambda: [], get_book=lambda _i: playing)
        app = SimpleNamespace(player=player, db=db, setting=lambda _k: False, emit=sent.append,
                              toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None))
        app._covers_replaced = lambda paths: Application._covers_replaced(app, paths)
        before = set(threading.enumerate())
        Application._on_scan_finished(app, None, {"added": []})
        Application._look_at_covers(app)
        for t in set(threading.enumerate()) - before:
            t.join(10)
        while GLib.MainContext.default().iteration(False):
            pass
        return sent
    return run


def test_replaced(textures, scanned, tmp_path):
    image = tmp_path / "cover.png"
    paint(image, RED, 1000)
    old = load(textures, image)
    assert color(textures, image) == RED
    paint(image, BLUE, 2000)
    scanned()
    assert load(textures, image) is not old
    assert color(textures, image) == BLUE


def test_a_picture_that_was_only_half_there(textures, scanned, tmp_path):
    image = tmp_path / "cover.png"
    paint(image, BLUE, 1000)
    whole = image.read_bytes()
    image.write_bytes(whole[:40])
    os.utime(image, (1000, 1000))
    assert load(textures, image) is None
    image.write_bytes(whole)
    assert scanned().count("library-changed") == 2
    assert load(textures, image) is not None


def test_every_view_is_told(textures, scanned, tmp_path):
    image = tmp_path / "cover.png"
    book = SimpleNamespace(id=1, path="b", tracks=[], chapters=[], cover_path=str(image))
    paint(image, RED, 1000)
    load(textures, image)
    assert scanned(book) == ["library-changed"]
    paint(image, BLUE, 2000)
    assert scanned(book) == ["library-changed", "book-changed", "library-changed"]
    load(textures, image)
    assert scanned(book) == ["library-changed"]


def test_unchanged_or_away_stays(textures, scanned, tmp_path):
    kept, away = tmp_path / "kept.png", tmp_path / "away.png"
    for p in (kept, away):
        paint(p, RED, 1000)
    before = [load(textures, p) for p in (kept, away)]
    away.unlink()                    # its drive was pulled out
    assert scanned() == ["library-changed"]
    assert [load(textures, p) for p in (kept, away)] == before


def test_the_tile_in_the_library_is_made_anew(textures, scanned, tmp_path, monkeypatch):
    library = pytest.importorskip("lectern.ui.library")
    monkeypatch.setattr(library, "TEXTURES", textures, raising=False)
    image = tmp_path / "cover.png"
    book = SimpleNamespace(id=1, title="Winter", author="", narrator="", series="", series_index="",
                           cover_path=str(image))
    page = SimpleNamespace(tile_size=152)
    paint(image, RED, 1000)
    load(textures, image)
    key = library.LibraryPage._cache_key(page, "grid", book)
    scanned()
    assert library.LibraryPage._cache_key(page, "grid", book) == key
    paint(image, BLUE, 2000)
    scanned()
    assert library.LibraryPage._cache_key(page, "grid", book) != key


def test_an_open_book_page_shows_it(tmp_path):
    detail = pytest.importorskip("lectern.ui.detail")
    shown = []
    fresh = SimpleNamespace(id=1, chapters=[], cover_path="new.png")
    page = SimpleNamespace(book=SimpleNamespace(id=1, chapters=[], cover_path=None), _chapter_rows=[],
                           app=SimpleNamespace(db=SimpleNamespace(get_book=lambda _i: fresh)),
                           cover=SimpleNamespace(set_book=lambda b: shown.append(b.cover_path)))
    detail.BookDetailPage._on_library_changed(page, None)
    assert shown == ["new.png"] and page.book.cover_path == "new.png"
