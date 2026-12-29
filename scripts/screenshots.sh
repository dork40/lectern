#!/usr/bin/env bash
# Render README screenshots headlessly (GTK Broadway backend) from a synthetic
# library in a throwaway XDG sandbox. Usage: scripts/screenshots.sh [out-dir]
# LECTERN_BIN=path/of/the/program takes the pictures with the Rust version,
# LECTERN_ON_X=1 on a private X server: without a browser Broadway draws one frame only, but dialogs in narrow windows
# need a second one and may come out empty.
# LECTERN_WINDOW=380x700 in a window of that size, LECTERN_LIBRARY_VIEW=list shows the library as a list.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "${1:-docs/screenshots}")
work=$(mktemp -d)
trap 'kill $broadway 2>/dev/null; rm -rf "$work"' EXIT
mkdir -p "$out"

export XDG_DATA_HOME=$work/data XDG_CACHE_HOME=$work/cache XDG_STATE_HOME=$work/state
export XDG_DATA_DIRS=$HOME/.local/share:/usr/local/share:/usr/share   # keep the user's icon theme
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 LECTERN_AUDIO_SINK="fakesink"
PY=${PYTHON:-python3}
[ -x .venv/bin/python ] && PY=.venv/bin/python
app=("$PY" -m lectern)
[ -n "${LECTERN_BIN:-}" ] && app=("$LECTERN_BIN")

if [ -n "${LECTERN_ON_X:-}" ]; then
  n=70
  while [ -e "/tmp/.X11-unix/X$n" ]; do n=$((n + 1)); done
  export GDK_BACKEND=x11 DISPLAY=":$n" GSK_RENDERER=cairo
  if command -v Xvfb >/dev/null; then
    Xvfb "$DISPLAY" -screen 0 1700x1100x24 >/dev/null 2>&1 & broadway=$!
  else
    Xvnc "$DISPLAY" -geometry 1700x1100 -depth 24 -SecurityTypes None -localhost -rfbport "$((5900 + n))" >/dev/null 2>&1 & broadway=$!
  fi
  sleep 1.5
else
  gtk4-broadwayd :9 >/dev/null 2>&1 & broadway=$!
fi
scripts/make-sample-library.sh "$work/books" >/dev/null

PYTHONPATH=. "$PY" - "$work/books" <<'PYEOF'
import os, sys, time
from gi.repository import GLib
from lectern.const import DB_PATH, ensure_dirs
from lectern.db import Database
from lectern.scanner import Scanner
ensure_dirs()
db = Database(DB_PATH)
db.add_folder(sys.argv[1])
db.set_setting("cover_auto_fetch", False)
db.set_setting("window_size", [int(n) for n in os.environ.get("LECTERN_WINDOW", "1100x760").split("x")])
db.set_setting("view", os.environ.get("LECTERN_LIBRARY_VIEW", "grid"))
loop = GLib.MainLoop()
sc = Scanner(db); sc.connect("finished", lambda *a: loop.quit()); sc.scan(); loop.run()
ids = {b.title: b.id for b in db.all_books()}
db.save_progress(ids["The Lantern Keeper"], 30.0); time.sleep(0.01)
db.save_progress(ids["The Quiet Orbit"], 55.0)
db.save_progress(ids["Small Hours"], 30.0, finished=True, touch=False)
db.set_setting("last_book", ids["The Quiet Orbit"])
PYEOF

shot() {  # shot <view> <file>
  LECTERN_VIEW=$1 LECTERN_SCREENSHOT="$out/$2" LECTERN_DELAY=2500 timeout 60 "${app[@]}" 2>/dev/null || true
  echo "  $out/$2"
}
echo "Writing screenshots:"
shot library library.png
shot nowplaying now-playing.png
shot book:Quiet book.png
shot sleep sleep-timer.png
shot stats stats.png
shot prefs preferences.png
