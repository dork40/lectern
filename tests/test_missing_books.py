"""Books that are gone when the library is scanned, for a reason the scan can't know: what the listener
left in them comes back with the files."""
import os
import shutil

from test_moved_books import assert_kept, lib  # noqa: F401 - lib is a fixture
from test_unmounted_subfolder import Drive


def test_drive_unmounted_at_the_first_scan_of_this_version(lib, monkeypatch):  # noqa: F811
    """An older version did not note where drives are mounted."""
    drive = Drive(lib, monkeypatch)
    (lib.a / "Summer.mp3").write_bytes(b"x" * 60)
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    lib.db.set_setting("mounts", [])
    drive.unmount()
    for _ in range(2):
        assert list(lib.scan()) == [str(lib.a / "Summer.mp3")]
    drive.mount()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_another_drive_in_the_place_of_a_library_folder(lib):  # noqa: F811
    winter, away = lib.a / "Winter.mp3", lib.tmp / "unplugged"
    old_id = lib.listened_to(winter)
    lib.a.rename(away)
    lib.a.mkdir()
    (lib.a / "Summer.mp3").write_bytes(b"x" * 60)
    assert list(lib.scan()) == [str(lib.a / "Summer.mp3")]
    shutil.rmtree(lib.a)
    away.rename(lib.a)
    books = lib.scan()
    assert list(books) == [str(winter)]
    assert_kept(lib, books[str(winter)], old_id)


def test_library_folder_that_goes_away_during_the_scan(lib, monkeypatch):  # noqa: F811
    paths = [lib.a / d / "Book.mp3" for d in ("one", "two")]
    for n, path in enumerate(paths):
        lib.listened_to(path, 5000 + n)
    away, walk = lib.tmp / "unplugged", os.walk

    def unplugged(top, **kw):
        for n, found in enumerate(walk(top, **kw)):
            yield found
            if str(top) == str(lib.a) and n == 1:
                lib.a.rename(away)
    with monkeypatch.context() as m:
        m.setattr(os, "walk", unplugged)
        books = lib.scan()
    assert sorted(books) == [str(p) for p in paths]
    away.rename(lib.a)
    assert {p: b.position for p, b in lib.scan().items()} == {str(p): 321.0 for p in paths}


def test_deleted_and_never_listened_to_leaves_nothing_behind(lib):  # noqa: F811
    (lib.a / "Winter.mp3").write_bytes(b"x" * 500)
    lib.scan()
    (lib.a / "Winter.mp3").unlink()
    assert lib.scan() == {}
    assert lib.db.fingerprints() == {}
