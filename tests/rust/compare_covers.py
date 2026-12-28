#!/usr/bin/env python3
"""Cover search of both versions against a stand-in on this computer: the same questions, the same answers in the same
order with the same scores. Nothing leaves the computer.

    tests/rust/compare_covers.py [ROUNDS]
"""
import json
import os
import random
import subprocess
import sys
import threading
import urllib.error
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(HERE))
from lectern import covers  # noqa: E402

TOOL = os.environ.get("LECTERN_TOOL") or HERE / "target/debug/lectern-tool"
WORDS = ("Harbour Lantern Winter the of and Süd Éclat Zwölf 3 Book Volume 12 a novel Unabridged (Abridged) [Edition] audiobook "
         "Narrated by Sea: Keeper's Tide-Tables Ænima ﬁne ½ St. Long Way narrator & Moon ☃").split(" ")
NAMES = ("Mara Ellison", "Jonah Pike", "J. R. Holt", "Holt", "Ünal Şahin", "Pike, Jonah", "Ann & Bo Reed", "Ann Reed and Lee Moss", "")
rng = random.Random(7)
answers, asked = {}, []


def title(most=7):
    return " ".join(rng.choices(WORDS, k=rng.randint(1, most)))


def make(want, author):
    """What the three services say this time."""
    def near():
        t = want.split(" ")
        rng.shuffle(t) if rng.random() < .3 else None
        return rng.choice((want, " ".join(t[:3]), want + ": " + title(3), want * 9, title(), want.upper() + " (Unabridged)"))

    def who():
        return rng.choice((author, author, rng.choice(NAMES), f"{rng.choice(NAMES)}, {author}"))
    n = rng.randint(0, 7)
    return {
        "itunes.apple.com": {"results": [{"collectionName": near(), "artistName": who(), **({"artworkUrl100": f"https://a/{i}/100x100bb.jpg"}
                                          if rng.random() < .8 else {"artworkUrl60": "https://a/60x60bb.jpg"} if i % 2 else {})} for i in range(n)]},
        "openlibrary.org": {"docs": [{"title": near(), "author_name": [who() for _ in range(i)], **({"cover_i": i} if i else {})}
                                     for i in range(n)]},
        "www.googleapis.com": {"items": [{"volumeInfo": {"title": near(), "authors": [who()], "imageLinks": {
            k: f"http://b/{k}?zoom=1&edge=curl" for k in rng.sample(("thumbnail", "smallThumbnail", "medium", "large"), 2)}}} for _ in range(n)]
                               + [{}]},
    }


class StandIn(BaseHTTPRequestHandler):
    def do_GET(self):
        host = self.path.split("/")[1]
        asked.append(self.path)
        a = answers.get(host)
        body = a if isinstance(a, bytes) else json.dumps(a).encode()
        self.send_response(500 if a is None else 200)
        self.send_header("Content-Length", len(body))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    env = {**os.environ, "LECTERN_COVER_SERVER": base}
    real = covers.http_get
    covers.http_get = lambda url, timeout=10: real(f"{base}/" + url.split("://", 1)[1], timeout)
    bad = 0
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 150
    for i in range(rounds):
        want, author = title(), rng.choice(NAMES)
        answers.clear()
        answers.update(make(want, author))
        if i % 10 == 3:
            answers["openlibrary.org"] = None
        if i % 10 == 6:
            answers["itunes.apple.com"] = b"no JSON"

        def ask(what):
            asked.clear()
            r = subprocess.run([TOOL, what, want, author], env=env, capture_output=True, text=True, check=True)
            return json.loads(r.stdout), sorted(asked)
        rust, questions = ask("covers")
        asked.clear()
        python = [[r.title, r.author, r.source, r.thumb_url, r.full_urls, r.square, r.score] for r in covers.search(want, author)]
        if python != rust or sorted(asked) != questions:
            bad += 1
            print(f"different for {want!r}, {author!r}")
        rust, questions = ask("best-cover")
        asked.clear()
        m = covers.best_match(covers.search(want, author, stop_when_good=True), want, author)
        if (m and [m.title, m.source, m.score]) != rust or sorted(asked) != questions:
            bad += 1
            print(f"another pick for {want!r}, {author!r}")
    server.shutdown()
    print(f"{rounds} searches compared, {bad} differences")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
