#!/usr/bin/python3
"""Stand-in for OwnTone (LECTERN_OWNTONE): the part of its web interface that Lectern uses. It reads the pipes at the
pace of a real device and notes in fake.log, beside its settings, what it was told. No sound, no network.

It says OWNTONE_AIRPLAY_SAMPLE_RATE somewhere, as an OwnTone with Lectern's fixes does.
"""
import hashlib
import json
import os
import re
import signal
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

CONF = Path(sys.argv[sys.argv.index("-c") + 1])
TEXT = CONF.read_text()
BASE, PIPE = CONF.parent, CONF.parent / "music/lectern.pcm"
PACE = 44100 * 4
state = {"playing": False, "volume": 60, "bytes": 0, "loud": 0}


def note(what, **more):
    with open(BASE / "fake.log", "a", encoding="utf-8") as f:
        f.write(json.dumps({"what": what, **more}) + "\n")


def speakers():
    if not (BASE / "owntone.db").exists():
        return []
    with sqlite3.connect(BASE / "owntone.db") as db:
        return db.execute("SELECT id, name, auth_key FROM speakers").fetchall()


def sound():
    pipe = os.open(PIPE, os.O_RDWR | os.O_NONBLOCK)
    while True:
        time.sleep(0.05)
        if not state["playing"]:
            continue
        try:
            d = os.read(pipe, PACE // 20)
        except BlockingIOError:
            continue
        state["bytes"] += len(d)
        state["loud"] = max(state["loud"], max(abs(s) for s in memoryview(d[:len(d) // 2 * 2]).cast("h")))


def texts():
    path = Path(f"{PIPE}.metadata")
    if not path.exists():
        return
    pipe, data = os.open(path, os.O_RDWR | os.O_NONBLOCK), b""
    while True:
        time.sleep(0.05)
        try:
            data += os.read(pipe, 1 << 20)
        except BlockingIOError:
            continue
        while b"</item>" in data:
            item, data = data.split(b"</item>", 1)
            import base64
            code = bytes.fromhex(re.search(rb"<code>(\w+)</code>", item)[1].decode()).decode()
            found = re.search(rb'<data encoding="base64">\s*(.*?)</data>', item, re.S)
            value = base64.b64decode(found[1]) if found else b""
            if code == "PICT":
                note(code, value=value.hex()[:8], sum=hashlib.sha1(value).hexdigest(), time=time.monotonic())
            else:
                note(code, value=value.decode())


class Api(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self):
        body = self.rfile.read(int(self.headers["Content-Length"] or 0))
        path, out = self.path.removeprefix("/api"), {}
        if path == "/state":
            out = state
        elif path.startswith("/search"):
            out = {"tracks": {"items": [{"id": 7, "data_kind": "pipe"}] if PIPE.exists() else []}}
        elif path == "/outputs":
            out = {"outputs": [{"id": str(i), "name": n, "volume": state["volume"]} for i, n, _ in speakers()]}
        elif self.command != "GET":
            note(f"{self.command} {path}", body=json.loads(body) if body else None)
            if "playback=start" in path or path == "/player/play":
                state["playing"] = True
            elif path in ("/player/pause", "/player/stop"):
                state["playing"] = False
            elif re.fullmatch(r"/outputs/\d+", path):
                state["volume"] = json.loads(body)["volume"]
        data = json.dumps(out).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_PUT = do_POST = answer


def end(*_):
    note("ended", **state)
    os._exit(0)


signal.signal(signal.SIGTERM, end)
note("started", pid=os.getpid(), speakers=speakers(), rate=os.environ["OWNTONE_AIRPLAY_SAMPLE_RATE"],
     devices=re.findall(r'^airplay "(.*)" \{', TEXT, re.M))
for f in (sound, texts):
    threading.Thread(target=f, daemon=True).start()
ThreadingHTTPServer(("127.0.0.1", int(re.search(r"^\tport = (\d+)", TEXT, re.M)[1])), Api).serve_forever()
