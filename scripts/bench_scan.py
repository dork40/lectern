#!/usr/bin/env python3
"""Time a first scan and a no-change rescan of a synthetic library.

    python scripts/bench_scan.py [books]   (needs ffmpeg)

Layout: Author NNN/<4 loose single-file books>.mp3 plus Author NNN/Series/NN.mp3
folder books, so both the album-grouping path and the numbered-parts path run.
"""
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tracemalloc

tmp = tempfile.mkdtemp(prefix="lectern-bench-")
for var in ("XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
    os.environ[var] = os.path.join(tmp, var)
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from lectern import scanner  # noqa: E402
from lectern.db import Database  # noqa: E402


def make_library(root, books):
    src = os.path.join(tmp, "src.mp3")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=22050:cl=mono",
                    "-t", "1", "-b:a", "32k", src], check=True)
    n = 0
    a = 0
    while n < books:
        author = os.path.join(root, f"Author {a:03d}")
        os.makedirs(os.path.join(author, "Series"))
        for title in ("Winter Road", "The Glass Owl", "Harbour Lights", "Quiet Engines"):
            shutil.copy(src, os.path.join(author, f"{title}.mp3"))
        for p in range(3):
            shutil.copy(src, os.path.join(author, "Series", f"{p + 1:02d}.mp3"))
        n += 5
        a += 1


def scan(db, root):
    s = scanner.Scanner.__new__(scanner.Scanner)
    s.db = db
    s._progress = lambda done, total: None
    stats = {"added": [], "updated": 0, "removed": 0, "errors": 0}
    t = time.perf_counter()
    s._scan_root(root, False, stats)
    return time.perf_counter() - t, stats


def main():
    books = int(sys.argv[1]) if len(sys.argv) > 1 else 1000
    # LECTERN_BENCH_LATENCY_MS=2 emulates a slow disk/NFS: every tag read waits first
    latency = float(os.environ.get("LECTERN_BENCH_LATENCY_MS", "0")) / 1000
    if latency:
        read = scanner.metadata.read_file
        scanner.metadata.read_file = lambda path: (time.sleep(latency), read(path))[1]
    if "LECTERN_SCAN_THREADS" in os.environ:
        scanner.SCAN_THREADS = int(os.environ["LECTERN_SCAN_THREADS"])
        scanner._build_ahead.__defaults__ = (scanner.SCAN_THREADS,)
    root = os.path.join(tmp, "lib")
    make_library(root, books)
    db = Database(os.path.join(tmp, "library.db"))
    db.add_folder(root) if hasattr(db, "add_folder") else None
    tracemalloc.start()
    first, st = scan(db, root)
    peak = tracemalloc.get_traced_memory()[1]
    tracemalloc.stop()
    print(f"first scan: {first:.2f} s, {len(st['added'])} books, peak {peak / 1e6:.1f} MB traced")
    getattr(scanner, "save_album_cache", lambda: None)()
    scanner._album_cache.clear()        # a fresh app start: only what's on disk
    if hasattr(scanner, "load_album_cache"):
        scanner.load_album_cache()
    again, st = scan(db, root)
    print(f"rescan (fresh start, nothing changed): {again * 1000:.0f} ms, updated {st['updated']}")
    again, st = scan(db, root)
    print(f"rescan (warm cache): {again * 1000:.0f} ms")
    shutil.rmtree(tmp)


if __name__ == "__main__":
    main()
