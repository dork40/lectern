"""A book opened from the file manager that Lectern knows already, in another place or in another way."""
import shutil

import pytest
from test_moved_books import assert_kept, lib  # noqa: F401 - lib is a fixture
from test_next_file import tone
from test_unmounted_subfolder import Drive

from lectern import scanner
from lectern.models import Book, Track
from lectern.player import GLib, Player


@pytest.mark.parametrize("scan_saw_it", [True, False])
def test_renamed_and_opened_before_the_scan_is_done(lib, scan_saw_it, monkeypatch):  # noqa: F811
    old, new = lib.a / "one" / "Winter.mp3", lib.a / "two" / "Winter Road.mp3"
    old_id = lib.listened_to(old)
    old.parent.rename(new.parent)
    (new.parent / old.name).rename(new)
    if scan_saw_it:      # a running scan has written the new row, but not looked for the old one yet
        lib.db.upsert_book(scanner.build_book(scanner.candidate_for(str(new), lib.db.folders())))
    assert scanner.open_book(lib.db, str(new)) == old_id
    assert_kept(lib, lib.db.get_book(old_id), old_id)
    books = lib.scan()
    assert list(books) == [str(new)]
    assert_kept(lib, books[str(new)], old_id)


def test_opened_in_its_new_place_while_the_scan_is_running(lib, monkeypatch):  # noqa: F811
    old, new = lib.a / "Winter.mp3", lib.b / "Winter.mp3"
    old_id = lib.listened_to(old)
    old.rename(new)
    renamed = lib.scanner._renamed

    def meanwhile(roots):       # everything is scanned, nothing is settled yet
        assert scanner.open_book(lib.db, str(new)) == old_id
        lib.db.save_progress(old_id, 321.0)
        return renamed(roots)
    monkeypatch.setattr(lib.scanner, "_renamed", meanwhile)
    books = lib.scan()
    assert list(books) == [str(new)]
    assert_kept(lib, books[str(new)], old_id)


@pytest.mark.parametrize("missing_folder", [True, False])
def test_a_copy_does_not_take_the_place_of_a_book_on_an_unmounted_drive(lib, monkeypatch, missing_folder):  # noqa: F811
    drive = Drive(lib, monkeypatch)
    winter = drive.path / "Winter.mp3"
    old_id = lib.listened_to(winter)
    copy = lib.tmp / "Downloads" / "Winter.mp3"
    copy.parent.mkdir()
    shutil.copy(winter, copy)
    drive.unmount(leave_folder=not missing_folder)
    assert scanner.open_book(lib.db, str(copy)) != old_id
    drive.mount()
    assert_kept(lib, lib.scan()[str(winter)], old_id)


def test_a_disc_opens_its_book(lib):  # noqa: F811
    for disc in (1, 2):
        folder = lib.a / "Winter" / f"CD{disc}"
        folder.mkdir(parents=True)
        for n in (1, 2):
            (folder / f"0{n}.mp3").write_bytes(b"x" * disc * n)
    book = lib.scan()[str(lib.a / "Winter")]
    assert scanner.open_book(lib.db, str(lib.a / "Winter" / "CD2" / "01.mp3")) == book.id
    assert scanner.open_book(lib.db, str(lib.a / "Winter" / "CD2")) == book.id
    assert len(lib.db.all_books()) == 1


def wait_for(condition, seconds=10):
    loop, ok = GLib.MainLoop(), []

    def check():
        if condition():
            ok.append(True)
            loop.quit()
        return not ok
    GLib.timeout_add(20, check)
    guard = GLib.timeout_add_seconds(seconds, loop.quit)
    loop.run()
    if ok:
        GLib.source_remove(guard)
    return bool(ok)


def test_book_that_could_not_be_opened_plays_once_its_file_is_there(tmp_path, monkeypatch):
    """The last book is loaded when Lectern starts; it may have been moved, or its drive comes later."""
    monkeypatch.setenv("LECTERN_AUDIO_SINK", "fakesink sync=true async=true")
    player, errors = Player(), []
    player.connect("error", lambda _p, m: errors.append(m))
    tone(tmp_path / "new.wav", 8)
    book = Book(1, str(tmp_path / "old.wav"), "file", "Winter", duration=8.0,
                tracks=[Track(str(tmp_path / "old.wav"), 8.0)])
    try:
        player.load(book, 5.0)
        assert wait_for(lambda: errors)
        assert player.position == 5.0
        player.play()                                   # still missing: says so again
        assert wait_for(lambda: len(errors) > 1)
        assert not player.playing and player.position == 5.0
        book.tracks = [Track(str(tmp_path / "new.wav"), 8.0)]
        player.play()
        assert wait_for(lambda: player.position > 5.2)
        assert player.playing and player.position < 7
    finally:
        player.shutdown()
