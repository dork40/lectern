import os
import threading
import time

import pytest

from lectern import metadata, scanner
from lectern.metadata import FileInfo
from lectern.scanner import Candidate


@pytest.fixture
def reads(monkeypatch):
    calls, threads = [], set()

    def fake_read(path):
        calls.append(path)
        threads.add(threading.current_thread().name)
        time.sleep(0.01)                  # a slow disk, so the pool really overlaps
        info = FileInfo(path=str(path))
        info.tags = {"album": "Same" if "same" in os.path.basename(path) else os.path.basename(path)}
        return info

    monkeypatch.setattr(metadata, "read_file", fake_read)
    monkeypatch.setattr(scanner, "_album_cache", {})
    monkeypatch.setattr(scanner, "_info_cache", {})
    return calls, threads


def _touch(path):
    path.write_bytes(b"x")
    return str(path)


def test_prefetch_groups_like_serial_and_reads_each_file_once(tmp_path, reads):
    calls, threads = reads
    files = [_touch(tmp_path / n) for n in ("same a.mp3", "Winter Road.mp3", "same b.mp3", "Glass Owl.mp3")]
    serial = scanner.group_files(files, album=lambda f: metadata.read_file(f).tags["album"].casefold())
    calls.clear()
    threads.clear()
    assert scanner.group_files(files) == serial
    assert sorted(calls) == sorted(files)              # one open per file
    assert any(t.startswith("lectern-scan") for t in threads)
    # build_book reuses the grouping reads: no second open
    for f in files:
        scanner.read_info(f)
    assert len(calls) == len(files)


def test_build_ahead_keeps_order_and_reports_errors_per_book(monkeypatch):
    def fake_build(c):
        time.sleep(0.002 * (5 - int(c.path)))         # later books finish first
        if c.path == "2":
            raise ValueError("broken tags")
        return {"path": c.path}

    monkeypatch.setattr(scanner, "build_book", fake_build)
    out = list(scanner._build_ahead([Candidate(str(i), "file") for i in range(5)], threads=2))
    assert [r["path"] for r in out if not isinstance(r, Exception)] == ["0", "1", "3", "4"]
    assert isinstance(out[2], ValueError)


def test_build_ahead_look_ahead_is_bounded(monkeypatch):
    started = []
    monkeypatch.setattr(scanner, "build_book", lambda c: started.append(c.path) or c.path)
    gen = scanner._build_ahead([Candidate(str(i), "file") for i in range(100)], threads=2)
    next(gen)
    scanner._pool().submit(lambda: None).result()      # let queued work drain
    time.sleep(0.05)
    assert len(started) <= 2 * 4 + 1
    assert list(gen) == [str(i) for i in range(1, 100)]


def test_single_thread_setting_stays_serial(monkeypatch, tmp_path, reads):
    calls, threads = reads
    monkeypatch.setattr(scanner, "SCAN_THREADS", 1)
    files = [_touch(tmp_path / n) for n in ("a.mp3", "b.mp3")]
    scanner.group_files(files)
    assert not any(t.startswith("lectern-scan") for t in threads)
