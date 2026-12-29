"""A book moved or renamed on disk is still the same book: place, bookmarks, speed and statistics stay."""
import shutil
from types import SimpleNamespace

import pytest

from lectern import metadata, scanner
from lectern.app import Application
from lectern.db import Database
from lectern.metadata import FileInfo


@pytest.fixture
def lib(tmp_path, monkeypatch):
    def fake_read(path):
        return FileInfo(path=str(path), duration=1000.0)

    monkeypatch.setattr(metadata, "read_file", fake_read)
    monkeypatch.setattr(scanner, "_album_cache", {})
    monkeypatch.setattr(scanner, "_info_cache", {})
    monkeypatch.setattr(scanner, "ALBUM_CACHE_PATH", tmp_path / "albums.json")
    monkeypatch.setattr(scanner, "COVER_CACHE", tmp_path / "covers")
    monkeypatch.setattr(scanner.GLib, "idle_add", lambda *_: 0)
    return Library(tmp_path)


class Library:
    def __init__(self, tmp):
        self.tmp = tmp
        self.db = Database(tmp / "library.db")
        self.scanner = scanner.Scanner(self.db)
        self.stats = None
        self.scanner._done = lambda stats: None
        self.a, self.b = self.folder("a"), self.folder("b")

    def folder(self, name):
        path = self.tmp / name
        path.mkdir()
        self.db.add_folder(path)
        return path

    def scan(self):
        got = []
        idle_add = scanner.GLib.idle_add
        scanner.GLib.idle_add = lambda fn, *args: got.extend(args)
        try:
            self.scanner._run(False)
        finally:
            scanner.GLib.idle_add = idle_add
        self.stats = got[-1]
        assert self.stats["errors"] == 0
        return {b.path: b for b in self.db.all_books()}

    def listened_to(self, path, size=5000):
        """A book with everything a listener leaves behind."""
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(b"x" * size)
        book = self.scan()[str(path)]
        self.db.save_progress(book.id, 321.0)
        self.db.add_bookmark(book.id, 123.0, "the good part")
        self.db.set_rate(book.id, 1.4)
        self.db.set_overrides(book.id, {"title": "My Title"})
        self.db.add_listening(book.id, 600)
        return book.id


def assert_kept(lib, book, old_id):
    assert (book.position, book.rate, book.title) == (321.0, 1.4, "My Title")
    assert [(m["position"], m["note"]) for m in lib.db.bookmarks(book.id)] == [(123.0, "the good part")]
    # last_book, statistics and open pages all go by the id
    assert book.id == old_id
    assert [(i, s) for i, _title, s in lib.db.listening_by_book()] == [(book.id, 600.0)]
    assert book.tracks[0].path == book.path


def test_renamed_in_its_folder(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    (lib.a / "Winter.mp3").rename(lib.a / "Winter Road.mp3")
    books = lib.scan()
    assert list(books) == [str(lib.a / "Winter Road.mp3")]
    assert_kept(lib, books[str(lib.a / "Winter Road.mp3")], old_id)
    assert (lib.stats["added"], lib.stats["updated"], lib.stats["removed"]) == ([], 1, 0)


@pytest.mark.parametrize("source,target", [("a", "b"), ("b", "a")])
def test_moved_to_another_library_folder(lib, source, target):
    old, new = lib.tmp / source / "Winter.mp3", lib.tmp / target / "Winter.mp3"
    old_id = lib.listened_to(old)
    old.rename(new)
    books = lib.scan()
    assert list(books) == [str(new)]
    assert_kept(lib, books[str(new)], old_id)


def test_copied_first_and_removed_later(lib):
    """Moving to another drive: a scan in between sees both."""
    old, new = lib.a / "Winter.mp3", lib.b / "Winter.mp3"
    old_id = lib.listened_to(old)
    shutil.copy(old, new)
    assert len(lib.scan()) == 2
    old.unlink()
    books = lib.scan()
    assert list(books) == [str(new)]
    assert_kept(lib, books[str(new)], old_id)


def test_opened_from_outside_then_moved_into_the_library(lib):
    downloads = lib.tmp / "Downloads"
    downloads.mkdir()
    old = downloads / "Winter.mp3"
    old.write_bytes(b"x" * 5000)
    data = scanner.build_book(scanner.candidate_for(str(old), []))
    data["root"] = scanner.OPENED_ROOT
    old_id = lib.db.upsert_book(data)
    lib.db.save_progress(old_id, 321.0)
    old.rename(lib.a / "Winter.mp3")
    book = lib.scan()[str(lib.a / "Winter.mp3")]
    assert (book.id, book.position) == (old_id, 321.0)


@pytest.mark.parametrize("parts", [2, 4])
def test_moved_file_by_file_with_scans_in_between(lib, parts):
    """What a file manager does between two drives."""
    old, new = lib.a / "Winter", lib.b / "Winter"
    old.mkdir()
    new.mkdir()
    names = [f"0{n}.mp3" for n in range(1, parts + 1)]
    for n, name in enumerate(names):
        (old / name).write_bytes(b"x" * (100 + n))
    old_id = lib.scan()[str(old)].id
    lib.db.save_progress(old_id, 777.0)
    lib.db.add_bookmark(old_id, 5.0)
    for name in names:
        (old / name).rename(new / name)
        lib.scan()
    old.rmdir()
    books = lib.scan()
    assert list(books) == [str(new)]
    assert (books[str(new)].id, books[str(new)].position, len(lib.db.bookmarks(old_id))) == (old_id, 777.0, 1)
    assert not lib.db.get_setting("shrunk")


def test_moved_on_before_all_files_had_arrived(lib):
    first, second, third = (lib.a / n for n in ("one", "two", "three"))
    first.mkdir()
    for n in (1, 2, 3):
        (first / f"0{n}.mp3").write_bytes(b"x" * n)
    old_id = lib.scan()[str(first)].id
    lib.db.save_progress(old_id, 777.0)
    for source, target in ((first, second), (second, third)):
        target.mkdir()
        (source / "01.mp3").rename(target / "01.mp3")
        lib.scan()
        (source / "02.mp3").rename(target / "02.mp3")
        (source / "03.mp3").rename(target / "03.mp3")
        source.rmdir()
        if target == second:        # moved on while this one is not whole
            (target / "01.mp3").rename(lib.tmp / "01.mp3")
            lib.scan()
            (lib.tmp / "01.mp3").rename(target / "01.mp3")
    books = lib.scan()
    assert [(p, b.id, b.position) for p, b in books.items()] == [(str(third), old_id, 777.0)]


def test_back_from_the_trash_file_by_file(lib):
    book, trash = lib.a / "Winter", lib.tmp / "trash"
    book.mkdir()
    for n in (1, 2, 3):
        (book / f"0{n}.mp3").write_bytes(b"x" * n)
    old_id = lib.scan()[str(book)].id
    lib.db.save_progress(old_id, 777.0)
    book.rename(trash)
    assert lib.scan() == {}
    book.mkdir()
    for n in (1, 2):
        (trash / f"0{n}.mp3").rename(book / f"0{n}.mp3")
    lib.scan()
    book.rename(lib.a / "Winter Road")
    (trash / "03.mp3").rename(lib.a / "Winter Road" / "03.mp3")
    books = lib.scan()
    assert [(b.id, b.position) for b in books.values()] == [(old_id, 777.0)]


def test_moved_after_one_file_was_deleted(lib):
    old, new = lib.a / "Winter", lib.b / "Winter"
    old.mkdir()
    for n in (1, 2, 3):
        (old / f"0{n}.mp3").write_bytes(b"x" * n)
    old_id = lib.scan()[str(old)].id
    lib.db.save_progress(old_id, 777.0)
    (old / "03.mp3").unlink()
    lib.scan()
    old.rename(new)
    books = lib.scan()
    assert [(p, b.id, b.position) for p, b in books.items()] == [(str(new), old_id, 777.0)]


def test_a_file_missing_for_a_while(lib):
    book = lib.a / "Winter"
    book.mkdir()
    for n in (1, 2, 3):
        (book / f"0{n}.mp3").write_bytes(b"x" * n)
    lib.db.save_progress(lib.scan()[str(book)].id, 777.0)
    (book / "03.mp3").rename(lib.tmp / "away")
    lib.scan()
    assert lib.db.get_setting("shrunk")
    (lib.tmp / "away").rename(book / "03.mp3")
    assert lib.scan()[str(book)].position == 777.0
    assert not lib.db.get_setting("shrunk")


def test_a_copy_that_was_set_up_keeps_that(lib):
    """Cover, speed and sound chosen for the copy, but not listened to it."""
    old, new = lib.a / "Winter.mp3", lib.b / "Winter.mp3"
    old.write_bytes(b"x" * 5000)
    lib.db.save_progress(lib.scan()[str(old)].id, 321.0)
    shutil.copy(old, new)
    copy = lib.scan()[str(new)]
    lib.db.set_cover(copy.id, "/covers/mine.jpg", "user")
    lib.db.set_rate(copy.id, 1.7)
    lib.db.set_audio(copy.id, {"boost": 2.0})
    old.unlink()
    book = lib.scan()[str(new)]
    assert (book.position, book.cover_path, book.rate, book.audio) == \
        (321.0, "/covers/mine.jpg", 1.7, {"boost": 2.0})


def test_two_equal_copies_moved_at_once(lib):
    lib.listened_to(lib.a / "one.mp3")
    lib.listened_to(lib.a / "two.mp3")
    for n in ("one.mp3", "two.mp3"):
        (lib.a / n).rename(lib.b / n)
    books = lib.scan()
    assert sorted(books) == [str(lib.b / "one.mp3"), str(lib.b / "two.mp3")]
    assert [b.position for b in books.values()] == [321.0, 321.0]


def test_a_copy_with_its_own_place_is_left_alone(lib):
    lib.listened_to(lib.a / "Winter.mp3")
    shutil.copy(lib.a / "Winter.mp3", lib.b / "Winter.mp3")
    copy = lib.scan()[str(lib.b / "Winter.mp3")]
    lib.db.save_progress(copy.id, 50.0)
    (lib.a / "Winter.mp3").unlink()
    books = lib.scan()
    assert [(b.id, b.position) for b in books.values()] == [(copy.id, 50.0)]


def test_deleted_book_goes(lib):
    lib.listened_to(lib.a / "Winter.mp3")
    (lib.b / "Other.mp3").write_bytes(b"x" * 77)
    (lib.a / "Winter.mp3").unlink()
    assert list(lib.scan()) == [str(lib.b / "Other.mp3")]
    assert lib.stats["removed"] == 1


class FakePlayer:
    def __init__(self, book):
        self.book, self.signals = book, []

    def emit(self, name):
        self.signals.append(name)

    def unload(self):
        self.book = None


def test_playing_book_follows_its_files(lib):
    old = lib.a / "Winter"
    old.mkdir()
    for n in (1, 2):
        (old / f"0{n}.mp3").write_bytes(b"x" * n)
    player = FakePlayer(lib.scan()[str(old)])
    app = SimpleNamespace(player=player, _follow_files=lambda fresh: Application._follow_files(app, fresh), db=lib.db, setting=lambda _k: False, emit=lambda *_: None,
                          toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None))
    Application._on_scan_finished(app, None, lib.stats)
    assert player.signals == []                      # nothing moved: nothing to redraw
    old.rename(lib.b / "Winter Road")
    lib.scan()
    Application._on_scan_finished(app, None, lib.stats)
    assert player.book is not None                   # keeps playing
    assert [t.path for t in player.book.tracks] == [str(lib.b / "Winter Road" / f"0{n}.mp3") for n in (1, 2)]
    assert player.signals == ["book-changed"]
