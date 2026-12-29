"""A chapters file put beside a known book is noticed by the next ordinary scan, and a book that has
one is not read again while nothing changes."""
import os
from types import SimpleNamespace

import pytest

from lectern import metadata, scanner
from lectern.app import Application
from lectern.db import Database
from lectern.metadata import FileInfo
from lectern.sleeptimer import SleepTimer, TimerLogic

THREE = "0:00 Start\n1:00 Middle\n2:00 End\n"


@pytest.fixture
def lib(tmp_path, monkeypatch):
    lib = Library(tmp_path)

    def fake_read(path):
        lib.reads.append(os.path.basename(path))
        return FileInfo(path=str(path), duration=1000.0)

    monkeypatch.setattr(metadata, "read_file", fake_read)
    monkeypatch.setattr(scanner, "_album_cache", {})
    monkeypatch.setattr(scanner, "_info_cache", {})
    monkeypatch.setattr(scanner, "ALBUM_CACHE_PATH", tmp_path / "albums.json")
    monkeypatch.setattr(scanner, "COVER_CACHE", tmp_path / "covers")
    monkeypatch.setattr(scanner.GLib, "idle_add", lambda *_: 0)
    return lib


class Library:
    def __init__(self, tmp):
        self.reads = []
        self.root = tmp / "books"
        self.root.mkdir()
        self.db = Database(tmp / "library.db")
        self.db.add_folder(self.root)
        self.scanner = scanner.Scanner(self.db)

    def add(self, name):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * 5000)
        return path

    def scan(self):
        """Scan like the folder watcher does; returns the files that were read."""
        self.reads.clear()
        self.scanner._run(False)
        return sorted(self.reads)

    def book(self, path):
        return next(b for b in self.db.all_books() if b.path == str(path))

    def chapters(self, path):
        return [c.title for c in self.book(path).chapters]


@pytest.mark.parametrize("audio,text", [
    ("Winter/Winter.mp3", "Winter/chapters.txt"),
    ("Winter/Winter.m4b", "Winter/Chapters.TXT"),
    ("Winter/Winter.mp3", "Winter/winter.chapters.txt"),
    ("Winter.mp3", "Winter.chapters.txt"),                # loose in the library folder
    ("Winter/CD1/Winter.mp3", "Winter/CD1/chapters.txt"),   # the only file of the only disc
])
def test_added_changed_and_removed(lib, audio, text):
    book, side = lib.add(audio), lib.root / text
    assert lib.scan() == [book.name]
    before = lib.chapters(book)
    assert len(before) == 1

    side.write_text(THREE)
    assert lib.scan() == [book.name]
    assert lib.chapters(book) == ["Start", "Middle", "End"]
    assert lib.scan() == []

    side.write_text(THREE + "3:00 Afterword\n")
    assert lib.scan() == [book.name]
    assert lib.chapters(book) == ["Start", "Middle", "End", "Afterword"]
    assert lib.scan() == []

    side.unlink()
    assert lib.scan() == [book.name]
    assert lib.chapters(book) == before
    assert lib.scan() == []


def test_the_listener_keeps_everything(lib):
    path = lib.add("Winter/Winter.mp3")
    lib.scan()
    old = lib.book(path)
    lib.db.save_progress(old.id, 321.0)
    lib.db.add_bookmark(old.id, 123.0, "the good part")
    lib.db.set_rate(old.id, 1.4)
    lib.db.set_overrides(old.id, {"title": "My Title"})
    lib.db.add_listening(old.id, 600)
    side = path.with_name("chapters.txt")
    for change in (lambda: side.write_text(THREE), side.unlink):
        change()
        assert lib.scan() == ["Winter.mp3"]
        book = lib.book(path)
        assert (book.id, book.position, book.rate, book.title) == (old.id, 321.0, 1.4, "My Title")
        assert [(m["position"], m["note"]) for m in lib.db.bookmarks(book.id)] == [(123.0, "the good part")]
        assert [(i, s) for i, _title, s in lib.db.listening_by_book()] == [(book.id, 600.0)]


def test_only_the_book_it_belongs_to_is_read(lib):
    one, two = lib.add("Shelf/One.m4b"), lib.add("Shelf/Two.m4b")
    lib.scan()
    (lib.root / "Shelf/chapters.txt").write_text(THREE)      # could be either book's: ignored
    assert lib.scan() == []
    (lib.root / "Shelf/Two.chapters.txt").write_text(THREE)
    assert lib.scan() == ["Two.m4b"]
    assert (len(lib.chapters(one)), len(lib.chapters(two))) == (1, 3)
    assert lib.scan() == []


def test_second_book_in_the_folder_ends_the_shared_name(lib):
    one = lib.add("Shelf/One.m4b")
    (lib.root / "Shelf/chapters.txt").write_text(THREE)
    lib.scan()
    assert len(lib.chapters(one)) == 3
    lib.add("Shelf/Two.m4b")
    assert lib.scan() == ["One.m4b", "Two.m4b"]
    assert len(lib.chapters(one)) == 1
    assert lib.scan() == []


def test_book_of_several_files_does_not_use_one(lib):
    lib.add("Dune/01.mp3")
    lib.add("Dune/02.mp3")
    lib.scan()
    before = lib.chapters(lib.root / "Dune")
    side = lib.root / "Dune/chapters.txt"
    side.write_text(THREE)
    assert lib.scan() == []
    side.unlink()
    assert lib.scan() == []
    assert lib.chapters(lib.root / "Dune") == before and len(before) == 2


def test_opened_from_a_file_manager(lib):
    path = lib.add("Winter/Winter.mp3")
    path.with_name("chapters.txt").write_text(THREE)
    data = scanner.build_book(scanner.candidate_for(str(path), [str(lib.root)]))
    assert len(data["chapters"]) == 3
    lib.db.upsert_book(data)
    assert lib.scan() == []


def test_folder_is_not_listed_again_for_every_book(lib, monkeypatch):
    for n in range(20):
        lib.add(f"Book {n} of many.m4b")
    lib.scan()
    listed = []
    listdir = os.listdir
    monkeypatch.setattr(os, "listdir", lambda *a: listed.append(a) or listdir(*a))
    assert lib.scan() == []
    assert listed == []


class FakePlayer:
    playing = True
    rate = 1.0

    def __init__(self, book, position):
        self.book, self.position, self.signals = book, position, []

    @property
    def chapter_index(self):
        return self.book.chapter_index(self.position)

    @property
    def chapter(self):
        return self.book.chapters[self.chapter_index]

    def connect(self, *_a):
        pass

    def emit(self, name):
        self.signals.append(name)


def test_loaded_book_gets_the_new_chapters(lib):
    path = lib.add("Winter/Winter.mp3")
    lib.scan()
    player = FakePlayer(lib.book(path), 90.0)
    sleep = SleepTimer(player, lambda _k: 0)
    app = SimpleNamespace(player=player, sleep=sleep, db=lib.db, setting=lambda _k: False, emit=lambda *_: None,
                          toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None))
    loaded, stats = player.book, {"added": []}
    sleep.logic.start_end_of_chapter(player.chapter_index)
    Application._on_scan_finished(app, None, stats)
    assert player.signals == []                      # nothing changed: nothing to redraw

    path.with_name("chapters.txt").write_text(THREE)
    lib.scan()
    Application._on_scan_finished(app, None, stats)
    assert player.book is loaded and player.position == 90.0
    assert player.chapter.title == "Middle"
    assert player.signals == ["book-changed"]
    # "end of chapter" goes on to the end of the chapter playing now, instead of going off at once
    assert sleep.logic.mode == TimerLogic.CHAPTER
    assert not sleep.logic.expired(sleep._chapter_left(), player.chapter_index)
    assert sleep.remaining() == 30.0


@pytest.mark.parametrize("shared", [False, True])
def test_open_book_page_shows_the_new_chapters(lib, shared):
    detail = pytest.importorskip("lectern.ui.detail")
    path = lib.add("Winter/Winter.mp3")
    lib.scan()
    page = SimpleNamespace(app=SimpleNamespace(db=lib.db), book=lib.book(path), fills=0,
                           cover=SimpleNamespace(set_book=lambda _b: None))

    def fill():
        page.fills += 1
        page._chapter_rows = [SimpleNamespace(chapter=c) for c in page.book.chapters]

    page._fill = fill
    fill()
    changed = detail.BookDetailPage._on_library_changed
    changed(page, None)
    assert page.fills == 1                           # nothing changed: nothing to redraw
    path.with_name("chapters.txt").write_text(THREE)
    lib.scan()
    if shared:      # started from this page: the player has the same book and changed it first
        page.book.chapters = lib.book(path).chapters
    changed(page, None)
    assert page.fills == 2 and len(page._chapter_rows) == 3
