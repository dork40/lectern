#!/usr/bin/env python3
"""Measure the Python or the Rust Lectern on a private display, the same way for both.

    tests/rust/measure.py LIBRARY python|PATH-OF-THE-RUST-PROGRAM [--runs 7] [--seconds 30]

LIBRARY comes from make_library.py. Nothing of the running desktop is used: own X server, own D-Bus, own
data folders, no sound. "Cold" means that the program's own files are dropped from memory before the
start; what the running desktop also uses (GTK, glib) stays there, for both versions alike.
"""
import argparse
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent.parent
SCAN = """
import sys, time
from gi.repository import GLib
from lectern.const import DB_PATH, ensure_dirs
from lectern.db import Database
from lectern.scanner import Scanner
ensure_dirs(); db = Database(DB_PATH); loop = GLib.MainLoop()
if len(sys.argv) > 1:
    db.add_folder(sys.argv[1]); db.set_setting("cover_auto_fetch", False); db.set_setting("window_size", [1100, 760])
sc = Scanner(db); sc.connect("finished", lambda *a: loop.quit())
t = time.perf_counter(); sc.scan(); loop.run(); print(time.perf_counter() - t)
"""
SETUP = """
from lectern.const import DB_PATH, SCAN_VERSION
from lectern.db import Database
db = Database(DB_PATH); books = db.all_books()
for i, b in enumerate(books[:9]):
    db.save_progress(b.id, 30.0 + i)
long = next(b.id for b in books if b.title == "A Very Long Night")
db.save_progress(long, 4000.0); db.set_setting("last_book", long); db.set_setting("scan_version", SCAN_VERSION)
"""


class Bench:
    def __init__(self, library, program):
        self.library, self.program = library, program
        self.tmp = Path(tempfile.mkdtemp(prefix="lectern-measure-"))
        n = 80
        while Path(f"/tmp/.X11-unix/X{n}").exists():
            n += 1
        self.env = {
            "PATH": "/usr/bin:/bin", "HOME": str(self.tmp), "LANG": "C.UTF-8", "DISPLAY": f":{n}", "GDK_BACKEND": "x11",
            "XDG_RUNTIME_DIR": str(self.tmp / "run"), "XDG_DATA_HOME": str(self.tmp / "data"),
            "XDG_CACHE_HOME": str(self.tmp / "cache"), "XDG_STATE_HOME": str(self.tmp / "state"),
            "LECTERN_NON_UNIQUE": "1", "LECTERN_AUDIO_SINK": "fakesink sync=true async=true", "GTK_A11Y": "none",
            "GSETTINGS_BACKEND": "memory", "ADW_DISABLE_PORTAL": "1", "GSK_RENDERER": "cairo", "PYTHONPATH": str(HERE),
            "GST_REGISTRY": str(self.tmp / "gst.bin"),
        }
        (self.tmp / "run").mkdir(mode=0o700)
        server = shutil.which("Xvfb")
        cmd = [server, f":{n}", "-screen", "0", "1200x900x24"] if server else \
            ["Xvnc", f":{n}", "-geometry", "1200x900", "-depth", "24", "-SecurityTypes", "None", "-localhost", "-rfbport", str(5900 + n)]
        self.x = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        out = subprocess.run(["dbus-daemon", "--session", "--fork", "--print-address", "--print-pid"], env=self.env,
                             capture_output=True, text=True, check=True).stdout.split()
        self.env["DBUS_SESSION_BUS_ADDRESS"], self.bus = out[0], int(out[1])
        time.sleep(1)

    def close(self):
        self.x.terminate()
        os.kill(self.bus, signal.SIGTERM)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def python(self, code, *args):
        return subprocess.run(["/usr/bin/python3", "-c", code, *args], env=self.env, cwd=HERE, check=True,
                              capture_output=True, text=True).stdout

    def scan(self, *args):
        if self.program == "python":
            return float(self.python(SCAN, *args))
        tool = Path(self.program).with_name("lectern-tool")
        out = subprocess.run([tool, "scan", *args], env=self.env, check=True, capture_output=True, text=True).stdout
        return json.loads(out)["seconds"]

    def start(self):
        cmd = ["/usr/bin/python3", "-m", "lectern"] if self.program == "python" else [self.program]
        t = time.perf_counter()
        p = subprocess.Popen(cmd, env=self.env, cwd=HERE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        while True:
            r = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Lectern$"], env=self.env,
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            if r.stdout.strip():
                return p, time.perf_counter() - t
            if p.poll() is not None or time.perf_counter() - t > 60:
                sys.exit("the window never came")
            time.sleep(0.004)

    def stop(self, p):
        p.terminate()
        p.wait(20)

    def files_of(self, p):
        maps = Path(f"/proc/{p.pid}/maps").read_text()
        found = {m for m in re.findall(r"(/\S+)$", maps, re.M) if os.path.isfile(m)}
        found |= {str(f) for f in self.tmp.rglob("*") if f.is_file()}
        if self.program == "python":
            for top in ("/usr/lib/python3.14", str(HERE / "lectern"), "/usr/lib/girepository-1.0"):
                found |= {str(f) for f in Path(top).rglob("*") if f.is_file()}
        return found

    @staticmethod
    def forget(files):
        for f in files:
            try:
                fd = os.open(f, os.O_RDONLY)
            except OSError:
                continue
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
            os.close(fd)

    @staticmethod
    def cpu(p, seconds):
        def used():
            f = Path(f"/proc/{p.pid}/stat").read_text().rsplit(")", 1)[1].split()
            return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")
        a, t = used(), time.perf_counter()
        time.sleep(seconds)
        return 100 * (used() - a) / (time.perf_counter() - t)

    @staticmethod
    def memory(p):
        text = Path(f"/proc/{p.pid}/smaps_rollup").read_text()
        g = lambda k: int(re.search(rf"^{k}:\s+(\d+)", text, re.M)[1]) / 1024  # noqa: E731
        return {"pss_mb": round(g("Pss"), 1), "own_mb": round(g("Private_Clean") + g("Private_Dirty"), 1)}

    def play(self, p):
        subprocess.run(["gdbus", "call", "--session", "--dest", f"org.mpris.MediaPlayer2.lectern.test{p.pid}", "--object-path",
                        "/org/mpris/MediaPlayer2", "--method", "org.mpris.MediaPlayer2.Player.Play"], env=self.env, check=True,
                       stdout=subprocess.DEVNULL)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("library")
    ap.add_argument("program")
    ap.add_argument("--runs", type=int, default=7)
    ap.add_argument("--seconds", type=int, default=30)
    a = ap.parse_args()
    b = Bench(os.path.realpath(a.library), a.program if a.program == "python" else os.path.realpath(a.program))
    out = {}
    try:
        out["first_scan_s"] = round(b.scan(b.library), 2)
        out["rescan_ms"] = round(1000 * statistics.median(b.scan() for _ in range(5)))
        b.python(SETUP)
        p, _ = b.start()        # fills the caches for thumbnails, fonts and GStreamer
        time.sleep(12)
        files = b.files_of(p)
        b.stop(p)
        warm, cold = [], []
        for _ in range(a.runs):
            p, t = b.start()
            warm.append(t)
            time.sleep(1.5)
            b.stop(p)
        for _ in range(a.runs):
            b.forget(files)
            p, t = b.start()
            cold.append(t)
            time.sleep(1.5)
            b.stop(p)
        out["start_warm_ms"], out["start_cold_ms"] = (round(1000 * statistics.median(x)) for x in (warm, cold))
        p, _ = b.start()
        time.sleep(15)
        out["idle_cpu_percent"] = round(b.cpu(p, a.seconds), 2)
        out["memory_idle"] = b.memory(p)
        b.play(p)
        time.sleep(5)
        out["playing_cpu_percent"] = round(b.cpu(p, a.seconds), 2)
        out["memory_playing"] = b.memory(p)
        b.stop(p)
    finally:
        b.close()
    print(json.dumps(out, indent=1))


if __name__ == "__main__":
    main()
