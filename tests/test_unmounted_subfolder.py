"""A folder inside a library folder that is not mounted or can't be read for a while."""
import os
import shutil
import sys

import pytest
from test_library_folders import add, remove
from test_moved_books import assert_kept, lib  # noqa: F401 - lib is a fixture

from lectern import scanner

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="reads Linux' list of mounted drives")


@pytest.fixture
def drive(lib, monkeypatch):  # noqa: F811
    return Drive(lib, monkeypatch)


class Drive:
    """A folder in the library that a drive is mounted on, as far as the scanner can tell."""

    def __init__(self, lib, monkeypatch, name="My drive"):  # noqa: F811
        self.path, self.away = lib.a / name, lib.tmp / "unplugged"
        self.table = lib.tmp / "mountinfo"
        monkeypatch.setattr(scanner, "MOUNTINFO", str(self.table), raising=False)
        self.path.mkdir()
        self.mounted(True)

    def mounted(self, yes):
        lines = ["22 1 0:20 / / rw,relatime shared:1 - ext4 /dev/sda1 rw"]
        if yes:
            name = os.path.realpath(self.path).replace(" ", "\\040")
            lines.append(f"90 22 0:77 / {name} rw,relatime shared:2 - ext4 /dev/sdb1 rw")
        self.table.write_text("\n".join(lines) + "\n")

    def unmount(self, leave_folder=True):
        self.path.rename(self.away)
        if leave_folder:
            self.path.mkdir()
        self.mounted(False)

    def mount(self):
        if self.path.exists():
            self.path.rmdir()
        self.away.rename(self.path)
        self.mounted(True)


def fail_on(monkeypatch, *folders):
    """The folders answer with an error, as a network folder does when the server is away."""
    broken = {str(f) for f in folders}

    def failing(real):
        def call(path="."):
            if str(path) in broken:
                raise OSError(5, "Input/output error", str(path))
            return real(path)
        return call
    monkeypatch.setattr(os, "scandir", failing(os.scandir))
    monkeypatch.setattr(os, "listdir", failing(os.listdir))


@pytest.mark.parametrize("leave_folder", [True, False])
@pytest.mark.parametrize("other_books", [True, False])
def test_unmounted_drive_keeps_its_books(lib, drive, leave_folder, other_books):  # noqa: F811
    if other_books:
        (lib.a / "Summer.mp3").write_bytes(b"x" * 60)
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    drive.unmount(leave_folder)
    for _ in range(2):
        assert_kept(lib, lib.scan()[str(winter)], old_id)
        assert lib.stats["removed"] == 0
    drive.mount()
    books = lib.scan()
    assert len(books) == 1 + other_books
    assert_kept(lib, books[str(winter)], old_id)


def test_book_deleted_from_a_mounted_drive_goes(lib, drive):  # noqa: F811
    lib.listened_to(drive.path / "Winter.mp3")
    drive.unmount()
    lib.scan()
    drive.mount()
    (drive.path / "Winter.mp3").unlink()
    assert lib.scan() == {}


def test_library_folder_added_again_without_the_drive(lib, drive):  # noqa: F811
    """The way to get rid of books on a drive that is never coming back; if it does, so do they."""
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    drive.unmount()
    assert list(lib.scan()) == [str(winter)]
    remove(lib, lib.a)
    assert add(lib, lib.a) == {}
    assert lib.scan() == {}
    drive.mount()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_drive_unmounted_during_its_first_scan(lib, drive, monkeypatch):  # noqa: F811
    """A library from an older version, where no mounts were noted down yet."""
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    lib.db.set_setting("mounts", [])
    discover = scanner.discover

    def unmounted_first(*args, **kw):
        if not drive.away.exists():
            drive.unmount()
        return discover(*args, **kw)
    monkeypatch.setattr(scanner, "discover", unmounted_first)
    for _ in range(2):
        assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_drive_unmounted_during_the_scan(lib, drive, monkeypatch):  # noqa: F811
    """Whether it goes or comes back while the folders are read, what was seen may be the empty folder."""
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    discover = scanner.discover

    def unmounted_first(*args, **kw):
        if drive.path.exists() and not drive.away.exists():
            drive.unmount()
        return discover(*args, **kw)

    def mounted_after(*args, **kw):
        found = discover(*args, **kw)
        if drive.away.exists():
            drive.mount()
        return found
    monkeypatch.setattr(scanner, "discover", unmounted_first)
    assert_kept(lib, lib.scan()[str(winter)], old_id)
    monkeypatch.setattr(scanner, "discover", mounted_after)
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_copy_of_a_book_on_an_unmounted_drive_is_a_second_book(lib, drive):  # noqa: F811
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    drive.unmount()
    shutil.copy(drive.away / "Winter.mp3", lib.b / "Winter.mp3")
    books = lib.scan()
    assert_kept(lib, books[str(winter)], old_id)
    assert books[str(lib.b / "Winter.mp3")].position == 0


def test_drive_replaced_by_an_ordinary_folder(lib, drive):  # noqa: F811
    """Once all its books are in the folder itself, it is a folder like any other."""
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    drive.unmount()
    shutil.copy2(drive.away / "Winter.mp3", winter)
    assert_kept(lib, lib.scan()[str(winter)], old_id)
    winter.unlink()
    assert lib.scan() == {}


def test_emptied_or_deleted_folder_loses_its_books(lib, drive):  # noqa: F811
    (lib.a / "Summer.mp3").write_bytes(b"x" * 60)
    lib.listened_to(lib.a / "one" / "Winter.mp3")
    lib.listened_to(lib.a / "two" / "Autumn.mp3")
    (lib.a / "one" / "Winter.mp3").unlink()
    shutil.rmtree(lib.a / "two")
    assert list(lib.scan()) == [str(lib.a / "Summer.mp3")]


def test_folder_that_cannot_be_read_keeps_its_books(lib, monkeypatch):  # noqa: F811
    (lib.a / "Summer.mp3").write_bytes(b"x" * 60)
    winter = lib.a / "Author" / "Winter.mp3"
    old_id = lib.listened_to(winter)
    with monkeypatch.context() as m:
        fail_on(m, lib.a / "Author")
        for _ in range(2):
            assert_kept(lib, lib.scan()[str(winter)], old_id)
    winter.unlink()
    assert list(lib.scan()) == [str(lib.a / "Summer.mp3")]


def test_book_with_one_unreadable_disc_stays_whole(lib, monkeypatch):  # noqa: F811
    book = lib.a / "Winter"
    for disc in ("CD1", "CD2"):
        (book / disc).mkdir(parents=True)
        (book / disc / "01.mp3").write_bytes(b"x" * 500)
    old = lib.scan()[str(book)]
    lib.db.save_progress(old.id, 1500.0)
    with monkeypatch.context() as m:
        fail_on(m, book / "CD2")
        books = lib.scan()
    assert list(books) == [str(book)]            # and CD1 is not a book of its own
    assert (books[str(book)].id, books[str(book)].duration, books[str(book)].position) == (old.id, 2000.0, 1500.0)
    shutil.rmtree(book / "CD2")                  # really deleted: the book is shorter now
    assert [b.duration for b in lib.scan().values()] == [1000.0]
