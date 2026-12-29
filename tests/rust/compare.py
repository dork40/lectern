#!/usr/bin/env python3
"""Compare the Rust core with the Python version, value by value. Prints only counts and names of fields, so it
can be used with a copy of a real library.

    tests/rust/compare.py library FOLDER...    the books found in the folders, with all their data
    tests/rust/compare.py database FILE        a COPY of a library.db: read and stored again by the Rust version
    tests/rust/compare.py settings             everything the Python version can store, through both versions
    --show  names the differences (only for made-up data)
"""
import argparse
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent.parent
work = Path(tempfile.mkdtemp(prefix="lectern-compare-"))
ENV = {f"XDG_{k.upper()}_HOME": str(work / k) for k in ("data", "cache", "state")}
os.environ.update(ENV)
sys.path.insert(0, str(HERE))

from lectern import scanner  # noqa: E402
from lectern.const import DB_PATH, ensure_dirs  # noqa: E402
from lectern.db import DEFAULT_SETTINGS, Database  # noqa: E402

TOOL = os.environ.get("LECTERN_TOOL") or HERE / "target/debug/lectern-tool"


def rust(*args, env=None):
    out = subprocess.run([TOOL, *args], env={**os.environ, **(env or {})}, capture_output=True, text=True)
    if out.returncode:
        sys.exit(f"lectern-tool {args[0]} failed: {out.stderr}")
    return out.stdout


def as_json(data):
    d = dict(data)
    d["tracks"] = [t.__dict__ for t in d["tracks"]]
    d["chapters"] = [c.__dict__ for c in d["chapters"]]
    return d


def cover_bytes(path):
    return Path(path).read_bytes() if path else None


def library(folders, show):
    bad = books = 0
    for folder in folders:
        folder = os.path.realpath(folder)
        mine = []
        for c in scanner.discover(folder):
            d = as_json(scanner.build_book(c))
            d["image"] = cover_bytes(d["cover_path"])
            mine.append(d)
        scanner._info_cache.clear()
        shutil.rmtree(work / "cache", ignore_errors=True)
        theirs = json.loads(rust("find", folder))
        for d in theirs:
            d["image"] = cover_bytes(d["cover_path"])
        books += len(mine)
        if [d["path"] for d in mine] != [d["path"] for d in theirs]:
            bad += 1
            print("the books found are not the same" + (f": {set(d['path'] for d in mine) ^ set(d['path'] for d in theirs)}" if show else ""))
        there = {d["path"]: d for d in theirs}
        for d in mine:
            other = there.get(d["path"], d)
            fields = [k for k in d if k in other and d[k] != other[k]]
            if fields:
                bad += 1
                print(f"different: {', '.join(fields)}")
                if show:
                    print("  " + d["path"])
                    for k in fields:
                        print(f"    {k}: python {str(d[k])[:300]}\n    {k}: rust   {str(other[k])[:300]}")
    print(f"{books} books compared, {bad} differences")
    return bad


def dump(path):
    """Every table with every value, as stored."""
    con = sqlite3.connect(path)
    tables = [r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
    out = {t: sorted(map(repr, con.execute(f'SELECT * FROM "{t}"'))) for t in tables}
    out["schema"] = [r[0] for r in con.execute("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")]
    con.close()
    return out


def read_by_python(path):
    db = Database(path)
    out = {"books": sorted(repr(b) for b in db.all_books()), "folders": db.folders(), "days": db.listening_days(),
           "settings": {r["key"]: db.get_setting(r["key"]) for r in db._query("SELECT key FROM settings")},
           "bookmarks": [db.bookmarks(b.id) for b in db.all_books()]}
    db.close()
    return out


def database(file, show):
    ensure_dirs()
    source = sqlite3.connect(f"file:{file}?mode=ro", uri=True)
    target = sqlite3.connect(DB_PATH)
    source.backup(target)
    source.close()
    target.close()
    Database(DB_PATH).close()       # with the columns of this version
    before, seen = dump(DB_PATH), read_by_python(DB_PATH)
    rust("rewrite")
    after, seen_after = dump(DB_PATH), read_by_python(DB_PATH)
    bad = 0
    for t in before:
        if before[t] != after.get(t):
            bad += 1
            print(f"table {t} changed")
            if show:
                print("  before", set(before[t]) - set(after[t]), "\n  after ", set(after[t]) - set(before[t]))
    bad += seen != seen_after
    print(f"{sum(map(len, before.values()))} rows in {len(before) - 1} tables stored again by Rust, {bad} differences")
    return bad


def settings(show):
    """Fill a library with everything, also what no version knows, and send it through."""
    ensure_dirs()
    lib = work / "books"
    lib.mkdir()
    for i in range(12):
        (lib / f"Book {i}é.mp3").write_bytes(b"\xff\xfb" + bytes(400 + i))
    db = Database(DB_PATH)
    db.add_folder(str(lib))
    s = scanner.Scanner(db)
    scanner.GLib.idle_add = lambda *a: 0
    s._run(False)
    ids = [b.id for b in db.all_books()]
    for i, b in enumerate(ids):
        db.save_progress(b, 1.1 * i + 0.1, finished=i % 5 == 0)
        db.set_overrides(b, {"title": f"Ü \"{i}\" \\ ☃ 😀", "year": "", "series_index": f"{i}.5"})
        db.set_rate(b, 1 + i * 0.05)
        db.set_audio(b, {"boost": 1 + i / 7, "voice_clarity": True, "eq": [i, -i, 0, 0, 0, 12], "pitch": -0.5, "future": {"a": [1, 1e-7]}} if i % 2 else None)
        db.add_bookmark(b, i / 3, "note\nwith ☃")
        db.add_listening(b, 61.7 + i, f"2026-01-{i + 1:02d}")
    for k, v in DEFAULT_SETTINGS.items():
        db.set_setting(k, v)
    db.set_setting("of a later version", {"nested": [1, 2.5, None, "ü"], "big": 10**30, "small": 1e-9})
    db._exec("UPDATE books SET overrides=? WHERE id=?", ('{"title": "T", "rating": 5}', ids[0]))
    db._exec("CREATE TABLE of_a_later_version(a, b)")
    db._exec("INSERT INTO of_a_later_version VALUES(1.5, 'x')")
    db._exec("ALTER TABLE books ADD COLUMN later TEXT DEFAULT 'kept'")
    db.close()
    copy = work / "full.db"
    shutil.copy(DB_PATH, copy)
    for f in DB_PATH.parent.iterdir():
        f.unlink()
    bad = database(copy, show)
    # a scan by the other version finds nothing to do
    out = json.loads(rust("scan"))
    left = {k: v for k, v in out.items() if k != "seconds" and v}
    print(f"Rust scans after Python: {'nothing to do' if not left else left}")
    db = Database(DB_PATH)
    stats, scanner._album_cache = {}, {}
    s = scanner.Scanner(db)
    scanner.GLib.idle_add = lambda _fn, *a: stats.update(a[0]) if a else 0
    s._run(False)
    again = {k: v for k, v in stats.items() if v}
    print(f"Python scans after Rust: {'nothing to do' if not again else again}")
    return bad + bool(left) + bool(again)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("what", choices=("library", "database", "settings"))
    ap.add_argument("paths", nargs="*")
    ap.add_argument("--show", action="store_true")
    a = ap.parse_args()
    try:
        bad = {"library": lambda: library(a.paths, a.show), "database": lambda: database(a.paths[0], a.show),
               "settings": lambda: settings(a.show)}[a.what]()
    finally:
        shutil.rmtree(work)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
