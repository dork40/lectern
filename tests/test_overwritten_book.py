"""A different book saved over the file of an old one starts from the beginning, and what belonged to the old
one is kept out of sight. The same book, and every case where there is no telling, keeps its place."""
import shutil
import subprocess
from types import SimpleNamespace

import pytest
from test_moved_books import FakePlayer, lib  # noqa: F401 - lib is a fixture

from lectern import metadata, scanner
from lectern.app import Application
from lectern.db import REMOVED_ROOT
from lectern.metadata import FileInfo

OLD = ("The Winter Road", "Jane Doe", 1000)
NEW = ("Summer Fields", "John Smith", 2000)


@pytest.fixture
def fake(lib, monkeypatch):  # noqa: F811
    """Files that say what is in them: title|author|seconds|album. An empty one can't be read (yet)."""
    def read(path):
        title, author, seconds, album = (open(path, encoding="utf-8").read().strip() or "||0|").split("|")
        tags = {"title": title, "artist": author, "album": album}
        return FileInfo(path=str(path), duration=float(seconds), tags={k: v for k, v in tags.items() if v})
    monkeypatch.setattr(metadata, "read_file", read)
    return lib


def write(path, title, author, seconds, album="", size=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"{title}|{author}|{seconds}|{album}".ljust(size or 200 + int(seconds)), "utf-8")


def write_folder(folder, title, author, seconds, numbers=(1, 2, 3)):
    for n in numbers:
        write(folder / f"0{n}.mp3", f"Chapter {n}", author, seconds + n, title)


def leave(lib, path):  # noqa: F811
    """Everything a listener leaves in a book."""
    book = lib.scan()[str(path)]
    lib.db.save_progress(book.id, 321.0)
    lib.db.add_bookmark(book.id, 123.0, "the good part")
    lib.db.set_rate(book.id, 1.4)
    lib.db.set_audio(book.id, {"boost": 1.5})
    lib.db.add_listening(book.id, 600)
    return book.id


def left_in(lib, book_id):  # noqa: F811
    """The same, read back, whether the book is shown or not."""
    row = lib.db.row(book_id)
    [(position,)] = lib.db._query("SELECT position FROM progress WHERE book_id=?", (book_id,))
    return position, [(m["position"], m["note"]) for m in lib.db.bookmarks(book_id)], row["rate"], row["audio"]


ALL = (321.0, [(123.0, "the good part")], 1.4, '{"boost": 1.5}')


def assert_same(lib, path, old_id):  # noqa: F811
    for _ in range(2):
        book = lib.scan()[str(path)]
        assert book.id == old_id
        assert left_in(lib, old_id) == ALL


def assert_starts_over(lib, path, old_id, title=NEW[0]):  # noqa: F811
    for _ in range(2):      # and stays that way
        book = lib.scan()[str(path)]
        assert book.id != old_id
        assert (book.title, book.position, book.finished, book.rate, book.audio) == (title, 0.0, False, None, None)
        assert lib.db.bookmarks(book.id) == []
        assert left_in(lib, old_id) == ALL
        row = lib.db.row(old_id)
        assert (row["root"], row["title"], row["duration"]) == (REMOVED_ROOT, OLD[0], OLD[2])
    return book.id


# ------------------------------------------------------------ a different book
@pytest.mark.parametrize("new", [
    NEW,
    ("Summer Fields", "Jane Doe", 700),                 # the next one by the same author
    ("The Winter Storm of the Century", "Jane Doe", 700)])
def test_different_book_starts_over(fake, new):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    write(book, *new)
    new_id = assert_starts_over(fake, book, old_id, new[0])
    assert fake.db.get_book(old_id) is None
    assert [b.id for b in fake.db.all_books()] == [new_id]


def test_deleted_first_and_saved_later(fake):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    book.unlink()
    assert fake.scan() == {}
    write(book, *NEW)
    assert_starts_over(fake, book, old_id)


def test_folder_with_other_files(fake):
    folder = fake.a / "book"
    write_folder(folder, OLD[0], OLD[1], 300)
    old_id = leave(fake, folder)
    duration = fake.db.row(old_id)["duration"]
    write_folder(folder, NEW[0], NEW[1], 700)
    book = fake.scan()[str(folder)]
    assert (book.title, book.position, fake.db.bookmarks(book.id)) == (NEW[0], 0.0, [])
    assert left_in(fake, old_id) == ALL
    assert (fake.db.row(old_id)["title"], fake.db.row(old_id)["duration"]) == (OLD[0], duration)


@pytest.mark.parametrize("between", ["", "Chapter"])
def test_scanned_while_it_is_being_written(fake, between):
    """The file has no readable tags yet, or half of the folder is still the old book."""
    if between:
        book = fake.a / "book"
        write_folder(book, OLD[0], OLD[1], 300)
        old_id = leave(fake, book)
        write_folder(book, NEW[0], NEW[1], 700, (1, 2))
        assert fake.scan()[str(book)].id == old_id
        write_folder(book, NEW[0], NEW[1], 700)
    else:
        book = fake.a / "book.mp3"
        write(book, *OLD)
        old_id = leave(fake, book)
        book.write_text(" " * 50)
        assert fake.scan()[str(book)].id == old_id
        book.write_text(" " * 90)
        assert fake.scan()[str(book)].id == old_id
        write(book, *NEW)
    new = fake.scan()[str(book)]
    assert (new.id != old_id, new.title, new.position) == (True, NEW[0], 0.0)
    assert left_in(fake, old_id) == ALL
    assert fake.db.row(old_id)["title"] == OLD[0]
    assert not fake.db.get_setting(scanner.HALF_WRITTEN)


def test_the_old_file_put_back_brings_its_place(fake):
    book, aside = fake.a / "book.mp3", fake.tmp / "aside"
    write(book, *OLD)
    shutil.copy(book, aside)
    old_id = leave(fake, book)
    write(book, *NEW)
    new_id = assert_starts_over(fake, book, old_id)
    fake.db.save_progress(new_id, 55.0)
    shutil.copy(aside, fake.a / "again.mp3")            # beside the new one
    books = fake.scan()
    assert books[str(fake.a / "again.mp3")].id == old_id
    assert left_in(fake, old_id) == ALL
    assert (books[str(book)].id, books[str(book)].position) == (new_id, 55.0)


@pytest.mark.parametrize("listened", [True, False])
def test_the_old_file_put_back_over_the_new_one(fake, listened):
    book, aside = fake.a / "book.mp3", fake.tmp / "aside"
    write(book, *OLD)
    shutil.copy(book, aside)
    old_id = leave(fake, book)
    write(book, *NEW)
    new_id = assert_starts_over(fake, book, old_id)
    if listened:
        fake.db.save_progress(new_id, 55.0)
    shutil.copy(aside, book)
    assert_same(fake, book, old_id)


def test_the_loaded_book_is_let_go(fake):
    """What is loaded is the old one: its place must not go to the new one, or the other way round."""
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    player = FakePlayer(fake.db.get_book(old_id))
    player.unload = lambda: setattr(player, "book", None)
    app = SimpleNamespace(player=player, db=fake.db, setting=lambda _k: False, emit=lambda *_: None,
                          toast=lambda *_: None, watcher=SimpleNamespace(watch=lambda _r: None))
    write(book, *NEW)
    fake.scan()
    Application._on_scan_finished(app, None, fake.stats)
    assert player.book is None
    assert len(fake.stats["added"]) == 1


# ------------------------------------------------- opened before a scan saw it
@pytest.mark.parametrize("outside", [True, False])
def test_opened_from_the_file_manager(fake, outside):
    book = (fake.tmp / "Downloads" if outside else fake.a) / "book.mp3"
    write(book, *OLD)
    old_id = scanner.open_book(fake.db, str(book))
    assert leave(fake, book) == old_id
    write(book, *NEW)
    new_id = scanner.open_book(fake.db, str(book))
    assert new_id != old_id
    assert fake.db.get_book(new_id).title == NEW[0]
    assert scanner.open_book(fake.db, str(book)) == new_id
    assert_starts_over(fake, book, old_id)


@pytest.mark.parametrize("outside", [True, False])
def test_opened_with_other_tags_or_half_written(fake, outside):
    book = (fake.tmp / "Downloads" if outside else fake.a) / "book.mp3"
    write(book, *OLD)
    old_id = scanner.open_book(fake.db, str(book))
    leave(fake, book)
    for text in (("Summer Fields", "John Smith", 1000), ("Summer Fields", "John Smith", 1400)):
        write(book, *text, size=5000 + text[2])
        assert scanner.open_book(fake.db, str(book)) == old_id
        fake.scan()
    book.write_text("")
    assert scanner.open_book(fake.db, str(book)) == old_id
    assert left_in(fake, old_id) == ALL


# --------------------------------------------------------------- the same book
@pytest.mark.parametrize("new", [
    ("Summer Fields", "John Smith", 1000),              # all tags changed, the audio is as long as before
    ("Summer Fields", "John Smith", 1030),              # nearly as long
    ("The Winter Road", "Jane Doe", 1000),              # touched, or another cover
    ("The Winter Road", "Jane Doe", 1500),              # another edition
    ("The Winter Road", "John Smith", 1500),            # the narrator where the author was
    ("Winter Road (Unabridged)", "Doe, Jane", 1500),
    ("Jane Doe - Saga 1 - The Winter Road", "Jane Doe", 1500),
    ("The Wintr Road", "Jane Doe", 1500), ("Winterroad", "Jane Doe", 1500),
    ("The Winter Road [128 kbps]", "Jane Doe", 1500),
    ("Der Winterweg", "", 1500), ("", "", 1500), ("", "John Smith", 1500),      # tags missing
    ("Chapter 1", "Jane Doe", 1500), ("Track 01", "John Smith", 1500), ("Unknown Album", "John Smith", 1500),
    ("Зимняя дорога", "Джейн Доу", 1500)])              # the same name in other letters
def test_same_book_or_no_telling(fake, new):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    write(book, *new, size=5000)
    assert_same(fake, book, old_id)


@pytest.mark.parametrize("old", [("", "", 1000), ("Track 1", "Jane Doe", 1000), ("Unknown", "Unknown", 1000),
                                 ("wr_64kb", "", 1000), ("The Winter Road", "", 1000)])
def test_tags_that_said_nothing_before(fake, old):
    book = fake.a / "book.mp3"
    write(book, *old)
    old_id = leave(fake, book)
    write(book, *NEW)
    assert_same(fake, book, old_id)


def test_no_tags_before_and_only_the_folder_names_the_author(fake):
    book = fake.a / "John Smith" / "sf64.mp3"
    write(book, "", "", 1000)
    old_id = leave(fake, book)
    write(book, *NEW)
    assert_same(fake, book, old_id)


def test_the_file_had_the_new_name_all_along(fake):
    book = fake.a / "Summer Fields.mp3"
    write(book, "Opening", "Jane Doe", 1000)
    old_id = leave(fake, book)
    write(book, "Summer Fields", "Jane Doe", 1500)
    assert_same(fake, book, old_id)


def test_the_album_says_it_is_the_same(fake):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    write(book, "A Stranger Arrives", "Jane Doe", 1500, album="The Winter Road")
    assert_same(fake, book, old_id)


def test_the_listener_had_corrected_the_title(fake):
    book = fake.a / "book.mp3"
    write(book, "Bogus Words", "Jane Doe", 1000)
    old_id = leave(fake, book)
    fake.db.set_overrides(old_id, {"title": "Summer Fields"})
    write(book, *NEW)
    assert_same(fake, book, old_id)


def test_only_part_of_a_folder_is_other_audio(fake):
    folder = fake.a / "book"
    write_folder(folder, OLD[0], OLD[1], 300)
    old_id = leave(fake, folder)
    write(folder / "01.mp3", "Chapter 1", "John Smith", 900, "Summer Fields")
    assert_same(fake, folder, old_id)


def test_new_tags_first_and_another_edition_later(fake):
    """Each step alone is the same book, so both together are."""
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    write(book, NEW[0], NEW[1], OLD[2], size=5000)
    assert fake.scan()[str(book)].id == old_id
    write(book, *NEW)
    assert_same(fake, book, old_id)


def test_half_written_and_then_the_same_book(fake):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    book.write_text("")
    fake.scan()
    write(book, OLD[0], OLD[1], 1400)
    assert_same(fake, book, old_id)
    assert not fake.db.get_setting(scanner.HALF_WRITTEN)


def test_listened_to_since_it_was_half_replaced(fake):
    """The listener has taken it for his book then."""
    folder = fake.a / "book"
    write_folder(folder, OLD[0], OLD[1], 300)
    old_id = leave(fake, folder)
    write_folder(folder, NEW[0], NEW[1], 700, (1, 2))
    fake.scan()
    fake.db.save_progress(old_id, 321.0)
    write_folder(folder, NEW[0], NEW[1], 700)
    assert_same(fake, folder, old_id)


def test_nothing_is_noted_for_a_deleted_book(fake):
    book = fake.a / "book.mp3"
    write(book, *OLD)
    fake.scan()
    book.write_text("")
    fake.scan()
    assert fake.db.get_setting(scanner.HALF_WRITTEN)
    book.unlink()
    fake.scan()
    assert not fake.db.get_setting(scanner.HALF_WRITTEN)


def test_moved_with_the_new_book_saved_in_its_place(fake):
    book, moved = fake.a / "book.mp3", fake.b / "moved.mp3"
    write(book, *OLD)
    old_id = leave(fake, book)
    book.rename(moved)
    write(book, *NEW)
    books = fake.scan()
    assert (books[str(moved)].id, books[str(book)].position) == (old_id, 0.0)
    assert left_in(fake, old_id) == ALL


# ------------------------------------------------------------ real audio files
def tone(path, seconds, title, author, *args):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", f"sine=300:r=8000:d={seconds}",
                    "-metadata", f"title={title}", "-metadata", f"artist={author}", *args, str(path)], check=True)


@pytest.mark.skipif(not shutil.which("ffmpeg"), reason="needs ffmpeg")
@pytest.mark.parametrize("kind", ["mp3", "m4b", "flac"])
def test_real_files(lib, monkeypatch, kind):  # noqa: F811
    monkeypatch.setattr(metadata, "read_file", REAL_READ)
    book = lib.a / f"book.{kind}"
    tone(book, 60, *OLD[:2])
    old_id = leave(lib, book)
    tone(book, 60, *OLD[:2], "-b:a", "24k", "-ar", "16000")     # encoded again
    assert_same(lib, book, old_id)
    metadata.write_tags(str(book), {"title": "Winter Road, The", "author": "J. Doe"}, single_file=True)
    metadata.embed_cover(str(book), b"\xff\xd8\xff" + b"x" * 3000, "image/jpeg")
    assert_same(lib, book, old_id)
    new = lib.tmp / f"new.{kind}"
    tone(new, 90, *NEW[:2])
    whole = new.read_bytes()
    book.write_bytes(whole[:len(whole) // 3])                   # a scan while it is copied
    lib.scan()
    book.write_bytes(whole)
    got = lib.scan()[str(book)]
    assert (got.id != old_id, got.title, got.position) == (True, NEW[0], 0.0)
    assert got.duration == pytest.approx(90, abs=1)
    assert left_in(lib, old_id) == ALL


REAL_READ = metadata.read_file
