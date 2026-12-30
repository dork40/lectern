"""A book opened with "Open With" from a drive outside the library folders, and the drive unplugged."""
import os
import shutil
import sys

import pytest
from test_library_folders import add, remove
from test_moved_books import assert_kept, lib  # noqa: F401 - lib is a fixture

from lectern import scanner

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="reads Linux' list of mounted drives")


@pytest.fixture
def stick(lib, monkeypatch):  # noqa: F811
    return Stick(lib, monkeypatch)


class Stick:
    def __init__(self, lib, monkeypatch):  # noqa: F811
        self.lib, self.away = lib, lib.tmp / "unplugged"
        self.table = lib.tmp / "mountinfo"
        monkeypatch.setattr(scanner, "MOUNTINFO", str(self.table))
        self.path = lib.tmp / "media" / "My stick"
        self.path.mkdir(parents=True)
        self.mounted("/dev/sdb1")

    def mounted(self, device):
        lines = ["22 1 0:20 / / rw,relatime shared:1 - ext4 /dev/sda1 rw"]
        if device:
            name = os.path.realpath(self.path).replace(" ", "\\040")
            lines.append(f"90 22 0:77 / {name} rw,relatime shared:2 - vfat {device} rw")
        self.table.write_text("\n".join(lines) + "\n")

    def unplug(self, leave_folder=False):
        self.path.rename(self.away)
        if leave_folder:
            self.path.mkdir()
        self.mounted(None)

    def plug_in(self, name="My stick", device="/dev/sdb1"):
        if self.path.exists():
            self.path.rmdir()
        self.path = self.path.with_name(name)
        self.away.rename(self.path)
        self.mounted(device)


def open_with(lib, path):  # noqa: F811
    """What the app does with a file from the file manager."""
    if hasattr(scanner, "open_book"):
        return scanner.open_book(lib.db, str(path))
    c = scanner.candidate_for(str(path), lib.db.folders())
    book = next((b for b in lib.db.all_books() if b.path == c.path), None)
    if book:
        return book.id
    data = scanner.build_book(c)
    data["root"] = scanner.OPENED_ROOT
    return lib.db.upsert_book(data)


def listened_to(lib, path, size=5000):  # noqa: F811
    path.parent.mkdir(exist_ok=True)
    path.write_bytes(b"x" * size)
    book_id = open_with(lib, path)
    lib.db.save_progress(book_id, 321.0)
    lib.db.add_bookmark(book_id, 123.0, "the good part")
    lib.db.set_rate(book_id, 1.4)
    lib.db.set_overrides(book_id, {"title": "My Title"})
    lib.db.add_listening(book_id, 600)
    return book_id


def rows(lib):  # noqa: F811
    return lib.db._query("SELECT COUNT(*) AS n FROM books")[0]["n"]


@pytest.mark.parametrize("leave_folder", [True, False])
@pytest.mark.parametrize("scan_before", [True, False])
def test_back_with_its_place_when_the_stick_is(lib, stick, leave_folder, scan_before):  # noqa: F811
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    if scan_before:
        lib.scan()
    stick.unplug(leave_folder)
    for _ in range(2):
        assert lib.scan() == {}                  # can't be played now
    stick.plug_in()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_opened_again_before_a_scan(lib, stick):  # noqa: F811
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    stick.unplug()
    lib.scan()
    stick.plug_in()
    assert open_with(lib, winter) == old_id
    assert_kept(lib, lib.db.get_book(old_id), old_id)


def test_opened_again_under_another_mount_folder(lib, stick):  # noqa: F811
    old_id = listened_to(lib, stick.path / "Winter.mp3")
    stick.unplug()
    lib.scan()
    stick.plug_in(name="My stick1")
    assert open_with(lib, stick.path / "Winter.mp3") == old_id
    lib.db.save_progress(old_id, 321.0)
    books = lib.scan()
    assert list(books) == [str(stick.path / "Winter.mp3")]
    assert_kept(lib, books[str(stick.path / "Winter.mp3")], old_id)
    assert rows(lib) == 1


def test_folder_book_in_the_top_folder_of_the_stick(lib, stick):  # noqa: F811
    """The book is the mount folder itself, which may still be there without the stick."""
    for n in (1, 2):
        (stick.path / f"0{n}.mp3").write_bytes(b"x" * n)
    book_id = open_with(lib, stick.path)
    lib.db.save_progress(book_id, 1500.0)
    path = lib.db.get_book(book_id).path
    stick.unplug(leave_folder=True)
    assert lib.scan() == {}
    stick.plug_in()
    book = lib.scan()[path]
    assert (book.id, book.position, len(book.tracks)) == (book_id, 1500.0, 2)


def test_another_stick_on_the_same_folder(lib, stick):  # noqa: F811
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    stick.unplug(leave_folder=True)
    stick.mounted("/dev/sdc1")
    assert lib.scan() == {}
    stick.plug_in()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_library_from_an_older_version(lib, stick):  # noqa: F811
    """Nothing was noted about the drive yet."""
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    lib.db.set_setting("opened_from", {})
    stick.unplug()
    lib.scan()
    stick.plug_in()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_deleted_on_the_stick_or_the_computer_leaves_the_library(lib, stick):  # noqa: F811
    old_id = listened_to(lib, stick.path / "Winter.mp3")
    listened_to(lib, lib.tmp / "Downloads" / "Summer.mp3", 600)
    lib.scan()
    (stick.path / "Winter.mp3").unlink()
    shutil.rmtree(lib.tmp / "Downloads")
    assert lib.scan() == {}
    assert lib.stats["removed"] == 2
    assert lib.scan() == {}
    assert lib.stats["removed"] == 0
    (stick.path / "Winter.mp3").write_bytes(b"x" * 5000)     # restored from a backup
    books = lib.scan()
    assert list(books) == [str(stick.path / "Winter.mp3")]
    assert (books[str(stick.path / "Winter.mp3")].id, books[str(stick.path / "Winter.mp3")].position) == (old_id, 321.0)


def test_deleted_while_unplugged_does_not_come_back_with_the_stick(lib, stick):  # noqa: F811
    listened_to(lib, stick.path / "Winter.mp3")
    stick.unplug()
    lib.scan()
    (stick.away / "Winter.mp3").unlink()
    stick.plug_in()
    assert lib.scan() == {}


def test_never_listened_to_is_not_kept(lib, stick):  # noqa: F811
    (stick.path / "Winter.mp3").write_bytes(b"x" * 500)
    open_with(lib, stick.path / "Winter.mp3")
    stick.unplug()
    lib.scan()
    assert rows(lib) == 0
    assert not lib.db.get_setting("opened_from")


def test_copied_into_the_library_takes_the_place_along(lib, stick):  # noqa: F811
    old_id = listened_to(lib, stick.path / "Winter.mp3")
    stick.unplug()
    lib.scan()
    shutil.copy(stick.away / "Winter.mp3", lib.a / "Winter.mp3")
    books = lib.scan()
    assert list(books) == [str(lib.a / "Winter.mp3")]
    assert_kept(lib, books[str(lib.a / "Winter.mp3")], old_id)


def test_unreadable_for_a_while_stays(lib, stick, monkeypatch):  # noqa: F811
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    stat = os.stat

    def failing(path, *args, **kw):
        if str(path).startswith(str(stick.path)):
            raise OSError(5, "Input/output error", str(path))
        return stat(path, *args, **kw)
    with monkeypatch.context() as m:
        m.setattr(os, "stat", failing)
        m.setattr(os.path, "exists", lambda p: not str(p).startswith(str(stick.path)) and os.path.lexists(p))
        assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_share_opened_from_the_file_manager(lib, stick):  # noqa: F811
    """GNOME shows every network folder below one mount that is always there."""
    gvfs = lib.tmp / "gvfs"
    book = gvfs / "smb-share:server=nas,share=books" / "Winter.mp3"
    book.parent.mkdir(parents=True)
    with open(stick.table, "a", encoding="utf-8") as fh:
        fh.write(f"91 22 0:78 / {os.path.realpath(gvfs)} rw shared:3 - fuse.gvfsd-fuse gvfsd-fuse rw\n")
    old_id = listened_to(lib, book)
    book.parent.rename(lib.tmp / "away")
    assert lib.scan() == {}
    (lib.tmp / "away").rename(book.parent)
    assert_kept(lib, lib.scan()[str(book)], old_id)


def test_stick_as_a_library_folder_later(lib, stick):  # noqa: F811
    winter = stick.path / "Winter.mp3"
    old_id = listened_to(lib, winter)
    stick.unplug()
    lib.scan()
    stick.plug_in()
    assert_kept(lib, add(lib, stick.path)[str(winter)], old_id)
    assert remove(lib, stick.path) == {}
    assert lib.scan() == {}                      # removed on purpose: it does not come back by itself
