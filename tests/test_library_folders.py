"""A library folder that is renamed, removed and added again, or not there for a while."""
import os
import shutil
from types import SimpleNamespace

import pytest
from test_moved_books import assert_kept, lib  # noqa: F401 - lib is a fixture

from lectern import scanner
from lectern.app import Application


def app_for(lib):
    app = SimpleNamespace(db=lib.db, player=SimpleNamespace(book=None), emit=lambda *_: None,
                          set_setting=lib.db.set_setting, toast=lambda *_: None, rescan=lib.scan,
                          watcher=SimpleNamespace(watch=lambda _r: None),
                          scanner=SimpleNamespace(scan=lib.scan))
    return app


def add(lib, path):
    Application.add_folder(app_for(lib), str(path))
    return {b.path: b for b in lib.db.all_books()}


def remove(lib, path):
    Application.remove_folder(app_for(lib), str(path))
    return {b.path: b for b in lib.db.all_books()}


def test_renamed_and_added_under_the_new_name(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    new = lib.tmp / "renamed"
    lib.a.rename(new)
    lib.scan()                                   # not there: nothing is lost yet
    books = add(lib, new)
    assert list(books) == [str(new / "Winter.mp3")]
    assert_kept(lib, books[str(new / "Winter.mp3")], old_id)
    assert lib.stats["added"] == []
    books = remove(lib, lib.a)
    assert_kept(lib, books[str(new / "Winter.mp3")], old_id)


def test_renamed_new_name_added_before_the_old_one_is_removed(lib, monkeypatch):
    """Also when the folder can't be recognised, e.g. on a file system without creation times."""
    monkeypatch.setattr(scanner, "folder_id", lambda _p: [0, 0], raising=False)
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    new = lib.tmp / "renamed"
    lib.a.rename(new)
    assert len(add(lib, new)) == 2
    books = remove(lib, lib.a)
    assert list(books) == [str(new / "Winter.mp3")]
    assert_kept(lib, books[str(new / "Winter.mp3")], old_id)


def test_renamed_old_name_removed_before_the_new_one_is_added(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    new = lib.tmp / "renamed"
    lib.a.rename(new)
    assert remove(lib, lib.a) == {}
    books = add(lib, new)
    assert list(books) == [str(new / "Winter.mp3")]
    assert_kept(lib, books[str(new / "Winter.mp3")], old_id)


def test_removed_and_added_again(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    assert remove(lib, lib.a) == {}
    lib.scan()
    books = add(lib, lib.a)
    assert_kept(lib, books[str(lib.a / "Winter.mp3")], old_id)


def test_removed_books_are_gone_from_the_library(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    lib.db.save_progress(old_id, 1000.0, finished=True)
    (lib.a / "Never played.mp3").write_bytes(b"x" * 77)
    lib.scan()
    remove(lib, lib.a)
    lib.scan()
    assert lib.db.all_books() == []
    assert lib.db.get_book(old_id) is None       # not brought back as the last book either
    assert lib.db.finished_count() == 0
    assert [t for _i, t, _s in lib.db.listening_by_book()] == ["Removed book"]
    assert lib.db._query("SELECT COUNT(*) AS n FROM books")[0]["n"] == 1   # only what was listened to


@pytest.mark.parametrize("copy", [shutil.copytree, lambda a, b: os.system(f"cp -a '{a}' '{b}'")])
def test_unplugged_drive_and_a_copy_stay_two_books(lib, copy):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    new, away = lib.tmp / "backup", lib.tmp / "unplugged"
    copy(lib.a, new)
    lib.a.rename(away)
    books = add(lib, new)
    assert len(books) == 2
    assert_kept(lib, books[str(lib.a / "Winter.mp3")], old_id)
    assert books[str(new / "Winter.mp3")].position == 0
    away.rename(lib.a)
    assert {p: b.position for p, b in lib.scan().items()} == \
        {str(lib.a / "Winter.mp3"): 321.0, str(new / "Winter.mp3"): 0}


def test_unmounted_drive_leaves_an_empty_folder(lib):
    """/mnt/books is still a folder while nothing is mounted there."""
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    away = lib.tmp / "unplugged"
    lib.a.rename(away)
    lib.a.mkdir()
    for _ in range(2):
        assert_kept(lib, lib.scan()[str(lib.a / "Winter.mp3")], old_id)
    lib.a.rmdir()
    away.rename(lib.a)
    assert_kept(lib, lib.scan()[str(lib.a / "Winter.mp3")], old_id)


def test_folder_that_cannot_be_read_keeps_its_books(lib, monkeypatch):
    """A network folder that answers with an error looks empty to os.walk."""
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    real = os.scandir

    def scandir(path="."):
        if str(path) == str(lib.a):
            raise OSError(5, "Input/output error")
        return real(path)
    monkeypatch.setattr(os, "scandir", scandir)
    assert_kept(lib, lib.scan()[str(lib.a / "Winter.mp3")], old_id)


def test_emptied_folder_loses_its_books(lib):
    lib.listened_to(lib.a / "Winter.mp3")
    (lib.a / "Winter.mp3").unlink()
    assert lib.scan() == {}


def test_equal_copies_keep_their_own_places(lib):
    ids = {}
    for name, position in (("one", 10.0), ("two", 20.0), ("three", 30.0)):
        ids[name] = lib.listened_to(lib.a / name / "Winter.mp3")
        lib.db.save_progress(ids[name], position)
    new = lib.tmp / "renamed"
    lib.a.rename(new)
    remove(lib, lib.a)
    books = add(lib, new)
    assert {p: (b.id, b.position) for p, b in books.items()} == {
        str(new / "one" / "Winter.mp3"): (ids["one"], 10.0),
        str(new / "two" / "Winter.mp3"): (ids["two"], 20.0),
        str(new / "three" / "Winter.mp3"): (ids["three"], 30.0)}


def test_removed_while_a_scan_was_running(lib):
    """The scan may write the removed folder's books once more; the next one hides them again."""
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    lib.db._exec("DELETE FROM folders WHERE path=?", (str(lib.a),))
    assert lib.scan() == {}
    assert_kept(lib, add(lib, lib.a)[str(lib.a / "Winter.mp3")], old_id)


def test_renamed_back_again(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    new = lib.tmp / "renamed"
    lib.a.rename(new)
    add(lib, new)
    new.rename(lib.a)
    books = lib.scan()
    assert list(books) == [str(lib.a / "Winter.mp3")]
    assert_kept(lib, books[str(lib.a / "Winter.mp3")], old_id)


def test_opened_after_its_folder_was_removed(lib):
    old_id = lib.listened_to(lib.a / "Winter.mp3")
    remove(lib, lib.a)
    data = scanner.build_book(scanner.candidate_for(str(lib.a / "Winter.mp3"), []))
    data["root"] = scanner.OPENED_ROOT
    assert lib.db.upsert_book(data) == old_id
    assert_kept(lib, lib.scan()[str(lib.a / "Winter.mp3")], old_id)
