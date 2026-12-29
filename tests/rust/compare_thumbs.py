#!/usr/bin/env python3
"""The small cover pictures both versions keep in the cache: same names, same pixels, and each uses what the other made.

    tests/rust/compare_thumbs.py LIBRARY PATH-OF-THE-RUST-PROGRAM        (LIBRARY from make_library.py)
"""
import sys
import time
from collections import Counter
from pathlib import Path

import gi

gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf  # noqa: E402
from measure import SETUP, Bench  # noqa: E402


def look(program, library, keep=None):
    """Show the library for a while and return the thumbnails: name -> (pixels, time)."""
    b = Bench(library, program)
    try:
        b.scan(b.library)
        b.python(SETUP)
        folder = b.tmp / "cache/lectern/thumbs"
        folder.mkdir(parents=True, exist_ok=True)
        for name, data in (keep or {}).items():
            (folder / name).write_bytes(data)
        before = {p.name: p.stat().st_mtime_ns for p in folder.iterdir()}
        p, _ = b.start()
        time.sleep(6)
        b.stop(p)
        out = {}
        for f in folder.iterdir():
            pic = GdkPixbuf.Pixbuf.new_from_file(str(f))
            pixels = pic.get_width(), pic.get_height(), pic.get_has_alpha(), pic.read_pixel_bytes().get_data()
            out[f.name] = pixels, f.read_bytes(), before.get(f.name) == f.stat().st_mtime_ns
        return out
    finally:
        b.close()


def main():
    library, rust = str(Path(sys.argv[1]).resolve()), str(Path(sys.argv[2]).resolve())
    a = look("python", library)
    b = look(rust, library)
    both = a.keys() & b.keys()
    wrong = [n for n in both if a[n][0] != b[n][0]]
    # covers from inside audio files lie in the cache of each run, which has another path and so another name
    rest = [Counter(v[0] for n, v in x.items() if n not in both) for x in (a, b)]
    print(f"{len(a)} from Python, {len(b)} from Rust, {len(both)} with the same name, {len(wrong)} of them look different; "
          f"others the same: {rest[0] == rest[1]}")
    c = look(rust, library, {n: d for n, (_, d, _) in a.items()})
    again = sum(not kept for n, (_, _, kept) in c.items() if n in a)
    print(f"{again} of Python's were made again by Rust")
    return 0 if both and len(a) == len(b) and rest[0] == rest[1] and not wrong and not again else 1


if __name__ == "__main__":
    sys.exit(main())
