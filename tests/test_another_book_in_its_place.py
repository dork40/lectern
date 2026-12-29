"""Another book in the place of a known one: each keeps its own place. The same book with other tags or
another file keeps everything, and so does one where there is no telling."""
import shutil
from types import SimpleNamespace

import pytest
from test_moved_books import FakePlayer, assert_kept, lib  # noqa: F401 - lib is a fixture

from lectern import covers, metadata, scanner
from lectern.app import Application
from lectern.metadata import FileInfo


@pytest.fixture(autouse=True)
def from_the_file(lib, monkeypatch):  # noqa: F811
    def read(path):
        title, seconds = open(path).read().strip().split("|")
        return FileInfo(path=str(path), duration=float(seconds), tags={"title": title, "album": title} if title else {})
    monkeypatch.setattr(metadata, "read_file", read)


def write(path, title, seconds, size=None):
    path.parent.mkdir(exist_ok=True)
    path.write_text(f"{title}|{seconds}".ljust(size or 100 + int(seconds)))


def listened(lib, path, place):  # noqa: F811
    book = lib.scan()[str(path)]
    lib.db.save_progress(book.id, place)
    lib.db.add_bookmark(book.id, place, book.title)
    lib.db.set_rate(book.id, 1 + place / 1000)
    return book.id


def places(lib):  # noqa: F811
    """{name: (id, place, places of the bookmarks, speed)}"""
    return {p[len(str(lib.a)) + 1:]: (b.id, b.position, [m["position"] for m in lib.db.bookmarks(b.id)], b.rate)
            for p, b in lib.scan().items()}


def kept(book_id, place):
    return book_id, place, [place], 1 + place / 1000


def swap(a, b):
    a.rename(a.with_name("t"))
    b.rename(a)
    a.with_name("t").rename(b)


def test_moved_and_another_one_in_its_place(lib):  # noqa: F811
    book, moved = lib.a / "book.mp3", lib.a / "old" / "book.mp3"
    write(book, "Winter Road", 1000)
    old_id = listened(lib, book, 321.0)
    lib.db.add_listening(old_id, 600)
    lib.db.set_overrides(old_id, {"title": "My Title"})
    lib.db.set_rate(old_id, 1.4)
    lib.db._exec("UPDATE bookmarks SET position=123.0, note='the good part'")
    moved.parent.mkdir()
    book.rename(moved)
    write(book, "Summer Field", 2000)
    books = lib.scan()
    assert_kept(lib, books[str(moved)], old_id)
    new = books[str(book)]
    assert (new.title, new.position, new.rate, lib.db.bookmarks(new.id)) == ("Summer Field", 0.0, None, [])
    assert lib.stats["added"] == [new.id]
    assert {b.id for b in lib.scan().values()} == {old_id, new.id}


@pytest.mark.parametrize("titles", [("Winter Road", "Summer Field"), ("Saga 1", "Saga 2"), ("", "")])
def test_two_swap_their_names(lib, titles):  # noqa: F811
    one, two = lib.a / "one.mp3", lib.a / "two.mp3"
    write(one, titles[0], 1000)
    write(two, titles[1], 1005)
    first, second = listened(lib, one, 100.0), listened(lib, two, 200.0)
    swap(one, two)
    for _ in range(2):
        assert places(lib) == {"one.mp3": kept(second, 200.0), "two.mp3": kept(first, 100.0)}


def test_only_one_of_the_swapped_was_listened_to(lib):  # noqa: F811
    one, two = lib.a / "one.mp3", lib.a / "two.mp3"
    write(one, "", 1000)
    write(two, "", 2000)
    first, second = listened(lib, one, 100.0), lib.scan()[str(two)].id
    swap(one, two)
    assert places(lib) == {"one.mp3": (second, 0.0, [], None), "two.mp3": kept(first, 100.0)}


def test_the_playing_one_follows_its_files(lib):  # noqa: F811
    one, two = lib.a / "one.mp3", lib.a / "two.mp3"
    write(one, "", 1000)
    write(two, "", 2000)
    first = listened(lib, one, 100.0)
    player = FakePlayer(lib.db.get_book(first))
    app = SimpleNamespace(player=player, db=lib.db, setting=lambda _k: False, emit=lambda *_: None,
                          toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None),
                          _follow_files=lambda fresh: Application._follow_files(app, fresh))
    swap(one, two)
    lib.scan()
    Application._on_scan_finished(app, None, lib.stats)
    assert (player.book.id, player.book.path, player.book.tracks[0].path) == (first, str(two), str(two))


def test_all_renumbered_for_a_new_first_one(lib):  # noqa: F811
    paths = [lib.a / f"Book {n}.m4b" for n in (1, 2, 3, 4)]
    ids = []
    for n, path in enumerate(paths[:3], 1):
        write(path, f"Saga {n}", 1000 * n)
        ids.append(listened(lib, path, 100.0 * n))
    for n in (2, 1, 0):
        paths[n].rename(paths[n + 1])
    write(paths[0], "Saga: how it began", 700)
    got = places(lib)
    assert [got[p.name] for p in paths[1:]] == [kept(i, 100.0 * n) for n, i in enumerate(ids, 1)]
    assert got["Book 1.m4b"][1:] == (0.0, [], None)


def test_folders_swapped(lib):  # noqa: F811
    one, two = lib.a / "one", lib.a / "two"
    for folder, seconds in ((one, 1000), (two, 1500)):
        for n in (1, 2):
            write(folder / f"0{n}.mp3", "", seconds + n)
    first, second = listened(lib, one, 100.0), listened(lib, two, 200.0)
    swap(one, two)
    assert places(lib) == {"one": kept(second, 200.0), "two": kept(first, 100.0)}


def test_one_renamed_onto_the_other(lib):  # noqa: F811
    one, two, away = lib.a / "one.mp3", lib.a / "two.mp3", lib.tmp / "away"
    write(one, "Winter Road", 1000)
    write(two, "Summer Field", 2000)
    first, second = listened(lib, one, 100.0), listened(lib, two, 200.0)
    shutil.copy(one, away)
    two.replace(one)
    assert places(lib) == {"one.mp3": kept(second, 200.0)}
    assert places(lib) == {"one.mp3": kept(second, 200.0)}
    away.rename(lib.a / "back.mp3")             # what was in the first one is not lost
    assert places(lib) == {"one.mp3": kept(second, 200.0), "back.mp3": kept(first, 100.0)}


@pytest.mark.parametrize("title,seconds", [
    ("Winter Road", 1000),                      # cover or other tags
    ("Something Else", 1000), ("", 1000),       # title corrected or dropped
    ("Winter Road", 1004), ("Winter Road", 700),       # converted, cut, another edition
    ("Something Else", 1004),
    ("Something Else", 700),                    # the old audio is nowhere: no telling
])
def test_the_same_book_with_another_file(lib, title, seconds):  # noqa: F811
    book = lib.a / "book.mp3"
    write(book, "Winter Road", 1000)
    old_id = listened(lib, book, 321.0)
    write(book, title, seconds, 5000)
    assert places(lib) == {"book.mp3": kept(old_id, 321.0)}


@pytest.mark.parametrize("before,title,seconds", [
    ("Winter Road", "Winter Road", 700), ("Winter Road", "Winter Road (Unabridged)", 1500),
    ("Winter Road", "Quite Another", 1004), ("", "", 700), ("", "Winter Road", 700), ("Winter Road", "", 700)])
def test_the_original_put_aside(lib, before, title, seconds):  # noqa: F811
    """Converted or cut, and the file from before is kept in the library too."""
    book = lib.a / "book.mp3"
    write(book, before, 1000)
    old_id = listened(lib, book, 321.0)
    write(lib.a / "originals" / "book.mp3", before, 1000)
    write(book, title, seconds)
    got = places(lib)
    assert got["book.mp3"] == kept(old_id, 321.0)
    assert len(got) == 2


def test_title_corrected_in_lectern_first(lib):  # noqa: F811
    book = lib.a / "book.mp3"
    write(book, "Unknown Album", 1000)
    old_id = listened(lib, book, 321.0)
    lib.db.set_overrides(old_id, {"title": "Winter Road"})
    write(lib.a / "originals" / "book.mp3", "Unknown Album", 1000)
    write(book, "Winter Road", 1500)
    assert places(lib)["book.mp3"] == kept(old_id, 321.0)


def test_a_copy_that_was_there_before_does_not_take_over(lib):  # noqa: F811
    book = lib.a / "book.mp3"
    write(book, "Winter Road", 1000)
    write(lib.b / "copy.mp3", "Winter Road", 1000)
    old_id = listened(lib, book, 321.0)
    write(book, "Something Else", 700)
    assert places(lib)["book.mp3"] == kept(old_id, 321.0)


def test_a_better_file_renamed_onto_the_book(lib):  # noqa: F811
    """Known to the library for a while, but nobody has listened to it."""
    book, better = lib.a / "book.mp3", lib.a / "better.mp3"
    write(book, "Winter Road", 1000)
    write(better, "Winter Road, new recording", 1300)
    old_id = listened(lib, book, 321.0)
    better.replace(book)
    assert places(lib) == {"book.mp3": kept(old_id, 321.0)}


def test_nothing_is_half_done(lib, monkeypatch):  # noqa: F811
    book = lib.a / "book.mp3"
    write(book, "Winter Road", 1000)
    old_id = listened(lib, book, 321.0)
    before = lib.db.row(old_id)
    monkeypatch.setattr(lib.db, "upsert_book", lambda _d: 1 / 0)
    with pytest.raises(ZeroDivisionError):
        lib.db.detach({**before, "title": "x"}, {})
    assert lib.db.row(old_id) == before


def test_stopped_before_the_old_one_got_its_place(lib, monkeypatch):  # noqa: F811
    one, two = lib.a / "one.mp3", lib.a / "two.mp3"
    write(one, "", 1000)
    write(two, "", 2000)
    first, second = listened(lib, one, 100.0), listened(lib, two, 200.0)
    swap(one, two)
    with monkeypatch.context() as m:
        m.setattr(scanner.Scanner, "_settle_gone", lambda *_: None)
        lib.scan()
    assert places(lib) == {"one.mp3": kept(second, 200.0), "two.mp3": kept(first, 100.0)}


def test_the_moved_book_keeps_its_cover_from_the_internet(lib, monkeypatch):  # noqa: F811
    monkeypatch.setattr(covers, "COVER_CACHE", lib.tmp / "covers")
    book = lib.a / "book.mp3"
    write(book, "Winter Road", 1000)
    old_id = listened(lib, book, 321.0)

    def found(book_id, data):
        monkeypatch.setattr(covers, "search", lambda *_a, **_k: [1])
        monkeypatch.setattr(covers, "best_match", lambda *_: covers.CoverResult("", "", "", "", []))
        monkeypatch.setattr(covers, "fetch_image", lambda _u: (data, "image/png"))
        monkeypatch.setattr(covers.time, "sleep", lambda _s: 1 / 0)      # ends the worker
        got = []
        monkeypatch.setattr(covers.GLib, "idle_add", got.append)
        fetcher = covers.CoverFetcher.__new__(covers.CoverFetcher)
        covers.GObject.Object.__init__(fetcher)
        fetcher._queue, fetcher._pending, fetcher._offline_until = covers.queue.Queue(), set(), 0.0
        fetcher.enqueue(book_id, str(book), "", "")
        with pytest.raises(ZeroDivisionError):
            fetcher._worker()
        fetcher.connect("cover-found", lambda _f, i, path: lib.db.set_cover(i, path, "online"))
        got[0]()
    found(old_id, b"winter")
    book.rename(lib.a / "moved.mp3")
    write(book, "Summer Field", 2000)
    new_id = lib.scan()[str(book)].id
    assert new_id != old_id
    found(new_id, b"summer")
    assert [open(lib.db.get_book(i).cover_path, "rb").read() for i in (old_id, new_id)] == [b"winter", b"summer"]
