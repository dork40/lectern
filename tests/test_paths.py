import os
import sys
from pathlib import Path

import pytest

from lectern import paths


def test_linux_folders_follow_xdg():
    data, cache, state = paths.base_dirs("lectern", env={"XDG_CACHE_HOME": "/elsewhere"}, windows=False, home="/home/x")
    assert data == Path("/home/x/.local/share/lectern")
    assert cache == Path("/elsewhere/lectern")
    assert state == Path("/home/x/.local/state/lectern")


def test_windows_folders_are_below_localappdata():
    env = {"LOCALAPPDATA": "/Users/x/AppData/Local"}
    data, cache, state = paths.base_dirs("lectern", env=env, windows=True, home="/Users/x")
    assert data == Path("/Users/x/AppData/Local/Lectern")
    assert cache == data / "cache" and state == data / "logs"
    assert paths.base_dirs("lectern", env={}, windows=True, home="/Users/x")[0] == data


def test_inside(tmp_path):
    root = tmp_path / "books"
    assert paths.inside(str(root / "a" / "b.mp3"), str(root))
    assert not paths.inside(str(tmp_path / "books 2" / "b.mp3"), str(root))
    assert not paths.inside(str(root), str(root))


def test_system_folders_are_skipped_on_windows(monkeypatch):
    monkeypatch.setattr(paths, "IS_WINDOWS", True)
    assert paths.skip_dir("$RECYCLE.BIN") and paths.skip_dir("System Volume Information") and paths.skip_dir(".trash")
    assert not paths.skip_dir("$100 Startup")
    monkeypatch.setattr(paths, "IS_WINDOWS", False)
    assert not paths.skip_dir("$RECYCLE.BIN")


def test_display(monkeypatch):
    book = str(Path.home() / "Audiobooks")
    monkeypatch.setattr(paths, "IS_WINDOWS", False)
    assert paths.display(book).startswith("~")
    monkeypatch.setattr(paths, "IS_WINDOWS", True)
    assert paths.display(book) == book


@pytest.mark.skipif(sys.platform == "win32", reason="makes such paths, which Windows may refuse")
def test_no_book_from_a_path_windows_cannot_open(tmp_path, monkeypatch, caplog):
    """Windows lists files with long paths, but doesn't open them unless its setting for that is on."""
    from lectern import scanner
    folder = tmp_path / ("Title " + "y" * 120)
    folder.mkdir()
    short, long = tmp_path / "Short.m4b", folder / ("z" * 200 + ".m4b")
    short.touch()
    long.touch()
    assert len(str(long)) >= 260
    monkeypatch.setattr(scanner, "IS_WINDOWS", True)
    allowed = os.path.exists
    monkeypatch.setattr(os.path, "exists", lambda p: len(str(p)) < 260 and allowed(p))
    assert [c.path for c in scanner.discover(tmp_path)] == [str(short)]
    assert "too long for Windows" in caplog.text
    monkeypatch.setattr(os.path, "exists", allowed)       # the setting is on
    assert {c.path for c in scanner.discover(tmp_path)} == {str(short), str(long)}
