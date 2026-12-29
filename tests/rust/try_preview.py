#!/usr/bin/env python3
"""scripts/preview.py on a private display with made-up data: the original stays as it is, to the byte.

    tests/rust/try_preview.py LIBRARY      (from make_library.py; the preview is built if it isn't there)
"""
import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

from measure import HERE, SETUP, Bench

BUS = "org.mpris.MediaPlayer2.lectern-preview"


def state_of(folder):
    """Every file with its content and time."""
    return {str(f.relative_to(folder)): (hashlib.sha1(f.read_bytes()).hexdigest(), f.stat().st_mtime_ns)
            for f in sorted(folder.rglob("*")) if f.is_file()}


def main():
    b = Bench(str(Path(sys.argv[1]).resolve()), "python")
    b.env["HOME"] = str(b.tmp)
    b.env.pop("LECTERN_NON_UNIQUE")
    for var, folder in (("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")):      # `start` builds
        b.env[var] = os.environ.get(var) or str(Path.home() / folder)
    # `start` drops LECTERN_*, so the sound goes nowhere by GStreamer's own means
    b.env["GST_PLUGIN_FEATURE_RANK"] = "pulsesink:NONE,pipewiresink:NONE,alsasink:NONE,jackaudiosink:NONE,osssink:NONE,fakeaudiosink:MAX"
    old, new = b.tmp / "data/lectern", b.tmp / "data/lectern-preview"

    def preview(what):
        r = subprocess.run([HERE / "scripts/preview.py", what], env=b.env, capture_output=True, text=True)
        assert r.returncode == 0, r.stdout + r.stderr
        return r.stdout

    def call(method, *args):
        r = subprocess.run(["gdbus", "call", "--session", "--dest", BUS, "--object-path", "/org/mpris/MediaPlayer2",
                            "--method", method, *args], env=b.env, capture_output=True, text=True)
        return r.stdout

    def wait(what, f, seconds=20):
        end = time.monotonic() + seconds
        while not (got := f()):
            assert time.monotonic() < end, f"waited in vain for {what}"
            time.sleep(0.2)
        return got

    def status():
        return call("org.freedesktop.DBus.Properties.Get", "org.mpris.MediaPlayer2.Player", "PlaybackStatus")

    keep = HERE / "target/preview-kept"
    try:
        b.scan(b.library)
        b.python(SETUP)
        cover = b.tmp / "cache/lectern/covers/chosen-1.jpg"
        cover.write_bytes(b"\xff\xd8\xff chosen")
        db = sqlite3.connect(old / "library.db")
        ids = [r[0] for r in db.execute("SELECT id FROM books ORDER BY id LIMIT 2")]
        db.execute("UPDATE books SET cover_path=? WHERE id=?", (str(cover), ids[0]))
        db.execute("INSERT INTO settings VALUES('of a later version', '[1, 2.50]')")
        db.commit()
        (old / "airplay-pairings.json").write_text(json.dumps({"A": {"name": "TV", "auth_key": "00", "paired": 1}}))
        for running in (False, True):
            if running:     # Lectern has it open and wrote just now
                db = sqlite3.connect(old / "library.db")
                db.execute("UPDATE progress SET position=77.5 WHERE book_id=(SELECT min(book_id) FROM progress)")
                db.commit()
            else:
                db.close()
            before = state_of(b.tmp / "data/lectern"), state_of(b.tmp / "cache/lectern"), state_of(Path(b.library))
            print(preview("start").strip())
            wait("the preview", lambda: "Paused" in status())
            with sqlite3.connect(new / "library.db") as copy:
                assert copy.execute("SELECT value FROM settings WHERE key='of a later version'").fetchone()[0] == "[1, 2.50]"
                path = copy.execute("SELECT cover_path FROM books WHERE id=?", (ids[0],)).fetchone()[0]
                assert path == str(b.tmp / "cache/lectern-preview/covers/chosen-1.jpg") and Path(path).exists(), path
                place = copy.execute("SELECT position FROM progress ORDER BY book_id LIMIT 1").fetchone()[0]
                assert (place == 77.5) == running, place
            assert (new / "airplay-pairings.json").exists()
            call("org.mpris.MediaPlayer2.Player.Play")
            wait("the sound", lambda: "Playing" in status())
            time.sleep(4)
            assert "Going on" in preview("start"), "a second start shows the same one"
            time.sleep(1)
            assert "Playing" in status()
            if (HERE / "target/preview").exists():
                (HERE / "target/preview").rename(keep)      # `remove` would delete the program, too
            preview("remove")
            left = [p for p in b.tmp.rglob("*") if "preview" in p.name]
            assert not left and not status(), left
            if keep.exists():
                keep.rename(HERE / "target/preview")
            after = state_of(b.tmp / "data/lectern"), state_of(b.tmp / "cache/lectern"), state_of(Path(b.library))
            changed = [(f, x.get(f), y.get(f)) for x, y in zip(before, after) for f in x.keys() | y.keys() if x.get(f) != y.get(f)]
            assert not changed, f"the original was changed: {changed}"
            print(f"original unchanged ({sum(map(len, before))} files), {'in use' if running else 'not in use'} meanwhile")
        db.close()
    finally:
        if keep.exists() and not (HERE / "target/preview").exists():
            keep.rename(HERE / "target/preview")
        b.close()


if __name__ == "__main__":
    os.environ.pop("WAYLAND_DISPLAY", None)
    main()
