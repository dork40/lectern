"""An image put beside a known book is noticed by the ordinary scan, without reading the audio again."""
import os
from types import SimpleNamespace

import pytest
from test_chapters_file_rescan import lib  # noqa: F401 - lib is a fixture

from lectern import metadata
from lectern.app import Application
from lectern.metadata import FileInfo


def cover(lib, book):
    path = lib.book(book).cover_path
    return path and os.path.relpath(path, lib.root)


@pytest.mark.parametrize("audio,image", [
    (["Winter/Winter.mp3"], "Winter/cover.jpg"),
    (["Winter/Winter.m4b"], "Winter/scan 1.PNG"),
    (["Winter.mp3"], "Winter.jpg"),                            # loose in the library folder
    (["Winter/01.mp3", "Winter/02.mp3"], "Winter/cover.jpg"),
    (["Winter/CD1/Winter.mp3"], "Winter/CD1/cover.jpg"),
])
def test_added_and_removed(lib, audio, image):
    files = [lib.add(a) for a in audio]
    book = files[0].parent if len(files) > 1 else files[0]
    lib.scan()
    assert cover(lib, book) is None
    lib.db.save_progress(lib.book(book).id, 321.0)

    (lib.root / image).write_bytes(b"x")
    assert lib.scan() == []
    assert (cover(lib, book), lib.db.cover_source(lib.book(book).id)) == (image, "local")
    assert lib.scan() == []

    (lib.root / image).unlink()
    lib.scan()
    assert cover(lib, book) is None
    assert lib.scan() == []
    assert lib.book(book).position == 321.0


def test_removed_image_and_a_full_rescan(lib):
    book, image = lib.add("Winter/Winter.mp3"), lib.root / "Winter/cover.jpg"
    image.write_bytes(b"x")
    lib.scan()
    image.unlink()
    lib.scanner._run(True)
    assert cover(lib, book) is None


def test_another_book_s_image_is_not_taken(lib):
    one, two = lib.add("one.m4b"), lib.add("two.m4b")
    lib.scan()
    (lib.root / "two.jpg").write_bytes(b"x")
    (lib.root / "cover.jpg").write_bytes(b"x")
    lib.scan()
    assert (cover(lib, one), cover(lib, two)) == (None, "two.jpg")


@pytest.mark.parametrize("source", ["user", "online"])
def test_a_chosen_cover_stays(lib, source):
    book = lib.add("Winter/Winter.mp3")
    lib.scan()
    lib.db.set_cover(lib.book(book).id, str(lib.root / "mine.jpg"), source)
    (lib.root / "Winter/cover.jpg").write_bytes(b"x")
    assert lib.scan() == []
    assert cover(lib, book) == "mine.jpg"


def test_embedded_cover_comes_back(lib, monkeypatch):
    monkeypatch.setattr(metadata, "read_file", lambda p: FileInfo(
        path=str(p), duration=1000.0, has_cover=True, cover=(b"embedded", "image/jpeg")))
    book, image = lib.add("Winter/Winter.mp3"), lib.root / "Winter/cover.jpg"
    lib.scan()
    embedded = cover(lib, book)
    assert embedded.startswith("../covers/")
    image.write_bytes(b"x")
    lib.scan()
    assert cover(lib, book) == "Winter/cover.jpg"
    image.unlink()
    lib.scan()
    assert cover(lib, book) == embedded


def test_the_book_being_played_gets_it(lib):
    book = lib.add("Winter/Winter.mp3")
    lib.scan()
    player = SimpleNamespace(book=lib.book(book), signals=[])
    player.emit = player.signals.append
    app = SimpleNamespace(player=player, db=lib.db, setting=lambda _k: False, emit=lambda *_: None,
                          toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None))
    Application._on_scan_finished(app, None, {"added": []})
    assert player.signals == []
    (lib.root / "Winter/cover.jpg").write_bytes(b"x")
    lib.scan()
    Application._on_scan_finished(app, None, {"added": []})
    assert player.book.cover_path == str(lib.root / "Winter/cover.jpg")
    assert player.signals == ["book-changed"]


def test_a_folder_is_not_listed_again_for_every_book(lib, monkeypatch):
    for n in range(20):
        lib.add(f"Book {n} x.m4b")
    listed = []
    real = os.listdir
    monkeypatch.setattr(os, "listdir", lambda p=".": listed.append(str(p)) or real(p))
    assert len(lib.scan()) == 20
    assert listed == []
