import os

import pytest

from lectern import metadata, scanner
from lectern.metadata import FileInfo


@pytest.fixture
def reads(monkeypatch):
    calls = []

    def fake_read(path):
        calls.append(path)
        info = FileInfo(path=str(path))
        info.tags = {"album": "Same Album" if "same" in os.path.basename(path) else os.path.basename(path)}
        return info

    monkeypatch.setattr(metadata, "read_file", fake_read)
    monkeypatch.setattr(scanner, "_album_cache", {})
    monkeypatch.setattr(scanner, "_info_cache", {})
    return calls


def _touch(path, data=b"x"):
    with open(path, "wb") as fh:
        fh.write(data)
    return str(path)


def test_grouping_read_is_reused_by_build(tmp_path, reads):
    f = _touch(tmp_path / "Winter Road.mp3")
    assert scanner.album_of(f) == "winter road.mp3"
    scanner.read_info(f)
    assert reads == [f]                       # one open, not two
    scanner.read_info(f)
    assert reads == [f, f]                    # reuse is one-shot


def test_album_cache_survives_restart(tmp_path, reads):
    a = _touch(tmp_path / "same one.mp3")
    b = _touch(tmp_path / "same two.mp3")
    cache = tmp_path / "albums.json"
    assert scanner.group_files([a, b]) == [[a, b]]
    scanner.save_album_cache(cache)
    scanner._album_cache.clear()
    scanner._info_cache.clear()
    reads.clear()
    scanner.load_album_cache(cache)
    assert scanner.group_files([a, b]) == [[a, b]]
    assert reads == []                        # grouped without opening the files


def test_changed_file_is_read_again(tmp_path, reads):
    f = _touch(tmp_path / "Winter Road.mp3")
    cache = tmp_path / "albums.json"
    scanner.album_of(f)
    scanner.save_album_cache(cache)
    scanner._album_cache.clear()
    scanner.load_album_cache(cache)
    _touch(f, b"longer now")                  # size changes even if mtime doesn't
    reads.clear()
    scanner.album_of(f)
    assert reads == [f]


def test_save_drops_files_no_longer_seen(tmp_path, reads):
    a = _touch(tmp_path / "a.mp3")
    b = _touch(tmp_path / "b.mp3")
    cache = tmp_path / "albums.json"
    scanner.album_of(a)
    scanner.album_of(b)
    scanner.save_album_cache(cache, keep={a})
    scanner._album_cache.clear()
    scanner.load_album_cache(cache)
    assert [k[0] for k in scanner._album_cache] == [a]


def test_corrupt_cache_is_ignored(tmp_path, reads):
    cache = tmp_path / "albums.json"
    cache.write_text("{not json")
    scanner.load_album_cache(cache)
    assert scanner._album_cache == {}


def test_progress_is_throttled(monkeypatch):
    queued = []
    monkeypatch.setattr(scanner.GLib, "idle_add", lambda fn: queued.append(fn))
    s = scanner.Scanner.__new__(scanner.Scanner)
    for n in range(1, 5001):
        s._progress(n, 5000)
    assert 90 <= len(queued) <= 101
    queued.clear()
    for n in range(1, 4):
        s._progress(n, 3)
    assert len(queued) == 3                   # small libraries still report every book
