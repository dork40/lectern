#!/bin/sh
# The window tests, on a private display with their own D-Bus, folders and no sound. Nothing of the running desktop is
# used. Names or parts of names as arguments run only these tests. Needs Xvfb or Xvnc, and ffmpeg.
set -eu
cd "$(dirname "$0")/../.."
cargo build --quiet --tests -p lectern
test=$(cargo test --no-run -p lectern --test window --message-format=json 2>/dev/null |
    python3 -c 'import json,sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("target", {}).get("name") == "window" and m.get("executable"): print(m["executable"])' | tail -1)
work=$(mktemp -d)
n=90
while [ -e "/tmp/.X11-unix/X$n" ]; do n=$((n + 1)); done
if command -v Xvfb >/dev/null; then
    Xvfb ":$n" -screen 0 1400x1000x24 >/dev/null 2>&1 &
else
    Xvnc ":$n" -geometry 1400x1000 -depth 24 -SecurityTypes None -localhost -rfbport "$((5900 + n))" >/dev/null 2>&1 &
fi
x=$!
trap 'kill $x 2>/dev/null; rm -rf "$work"' EXIT
scripts/make-sample-library.sh "$work/books" >/dev/null
mkdir -m 700 "$work/run"
# a bus without services, so no portals or file system helpers are started
cat >"$work/bus.conf" <<EOF
<busconfig><type>session</type><listen>unix:dir=$work/run</listen><policy context="default">
<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
sleep 1
env -i PATH="$PATH" HOME="$work" LANG=C.UTF-8 TMPDIR="$work" DISPLAY=":$n" GDK_BACKEND=x11 XDG_RUNTIME_DIR="$work/run" \
    DBUS_SYSTEM_BUS_ADDRESS="unix:path=$work/none" GSETTINGS_BACKEND=memory GSK_RENDERER=cairo ADW_DISABLE_PORTAL=1 GIO_USE_VFS=local GIO_USE_VOLUME_MONITOR=unix \
    GTK_A11Y=none LECTERN_NON_UNIQUE=1 LECTERN_AUDIO_SINK="fakesink sync=true async=true" \
    LECTERN_TEST_BOOKS="$work/books" RUST_BACKTRACE="${RUST_BACKTRACE:-0}" \
    dbus-run-session --config-file="$work/bus.conf" -- "$test" "$@"
