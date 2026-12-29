"""pytest plugin: the Python version's own scanner tests, run against the Rust scanner.

    LECTERN_TOOL=target/debug/lectern-tool PYTHONPATH=tests/rust python3 -m pytest -p rust_scanner tests/test_moved_books.py ...

`Scanner._run` and `open_book` are replaced by calls of `lectern-tool`, working on the same database file. What a
test pretends (lengths, mounted drives, folders that can't be read, drives that go away in the middle of a
scan) is passed on.
"""
import json
import os
import subprocess

import pytest

from lectern import db, metadata, scanner

TOOL = os.environ["LECTERN_TOOL"]
real_walk, real_listdir, real_scandir, real_read = os.walk, os.listdir, os.scandir, metadata.read_file
real_folder_id, real_mountinfo = scanner.folder_id, scanner.MOUNTINFO
AUDIO = scanner.AUDIO_EXTS
real_settle = scanner.Scanner._settle_gone

# These look inside the Python scanner (which functions it calls how often), not at what it does.
INSIDE = {"test_folder_is_not_listed_again_for_every_book", "test_a_folder_is_not_listed_again_for_every_book",
          "test_only_the_book_it_belongs_to_is_read"}


def pytest_collection_modifyitems(items):
    for item in items:
        if item.originalname in INSIDE:
            item.add_marker(pytest.mark.skip(reason="checks calls inside the Python scanner"))


def refuses(call, path):
    try:
        r = call(path)
        if hasattr(r, "close"):
            r.close()
    except OSError as e:
        return e.errno == 5
    return False


def recorded():
    """The list in which a test's stand-in for read_file notes what was read."""
    for cell in getattr(metadata.read_file, "__closure__", None) or ():
        reads = getattr(cell.cell_contents, "reads", None)
        if isinstance(reads, list):
            return reads
    return []


def setup(database, full=False):
    top = os.path.dirname(database.path)
    everything = [d for d, _, _ in real_walk(top)]
    out = {"db": database.path, "full": full, "mountinfo": scanner.MOUNTINFO, "cache": str(scanner.COVER_CACHE.parent), "no_folder_ids": scanner.folder_id is not real_folder_id,
           "broken": [d for d in everything if refuses(os.scandir, d) or refuses(os.listdir, d)]}
    if metadata.read_file is not real_read:
        out["duration"], out["infos"] = 0.0, {}
        noted = list(recorded())
        for d, _, names in real_walk(top):
            for n in names:
                if os.path.splitext(n)[1].lower() in AUDIO:
                    p = os.path.join(d, n)
                    i = metadata.read_file(p)
                    cover = (i.cover or (metadata.extract_cover(p) if i.has_cover else None) or (b"",))[0].decode()
                    out["infos"][p] = {"duration": i.duration, "chapters": i.chapters, "tags": i.tags, "cover": cover or None}
        recorded()[:] = noted      # asking the stand-in here was not a read by the scanner
    return json.dumps(out) + "\n"


def environment(database):
    top = os.path.dirname(database.path)
    return {**os.environ, "XDG_CACHE_HOME": top, "XDG_DATA_HOME": top, "XDG_STATE_HOME": top}


class Tool:
    """A running scan that waits for an answer after everything it says."""
    now = None

    def __init__(self, database, full):
        self.p = subprocess.Popen([TOOL, "test-scan"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=environment(database))
        self.p.stdin.write(setup(database, full))
        self.p.stdin.flush()

    def next(self):
        line = self.p.stdout.readline()
        assert line, "lectern-tool stopped"
        return json.loads(line)

    def go_on(self):
        self.p.stdin.write("\n")
        self.p.stdin.flush()


def discover(root, unreadable=None):
    """Takes the place of scanner.discover, which some tests wrap: the search happens in the Rust scanner."""
    tool = Tool.now
    folders = os.walk(root)
    tool.go_on()
    while (event := tool.next())[0] == "dir":
        next(folders, None)
        tool.go_on()
    assert event[0] == "walked"
    for _ in folders:
        pass
    return []


def run(self, full):
    Tool.now = tool = Tool(self.db, full)
    while (event := tool.next())[0] != "done":
        if event[0] == "discover":
            scanner.discover(event[1], [])
        elif event[0] == "parted" and scanner.Scanner._settle_gone is not real_settle:
            tool.p.kill()       # the test lets the scan stop here
            tool.p.communicate()
            scanner.GLib.idle_add(lambda *_: 0, {"added": [], "updated": 0, "removed": 0, "errors": 0})
            return
        elif event[0] == "settle" and "_renamed" in vars(self):      # a test does something at this point of the scan
            self._folder_ids = {}
            self._renamed([])
        tool.go_on()
    recorded().extend(map(os.path.basename, event[2]))
    tool.p.stdin.close()
    assert tool.p.wait() == 0
    scanner.GLib.idle_add(lambda *_: 0, event[1])


def open_book(database, path):
    r = subprocess.run([TOOL, "test-open", path], input=setup(database), capture_output=True, text=True, env=environment(database))
    assert r.returncode == 0, r.stderr
    book, reads = json.loads(r.stdout)
    recorded().extend(map(os.path.basename, reads))
    return book


scanner.discover = discover
scanner.Scanner._run = run
scanner.open_book = open_book
assert db.Database
