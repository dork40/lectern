#!/bin/sh
# The window tests, on a private display with their own D-Bus, folders and no sound, in a network of their own where the
# only devices are the stand-ins from fake_devices.py. Nothing of the running desktop is used, and nothing at home can
# be found. Names or parts of names as arguments run only these tests. Needs Xvfb or Xvnc, ffmpeg, openssl, iproute2 and
# python-cryptography.
set -eu
cd "$(dirname "$0")/../.."
if [ "${1:-}" != --private ]; then
    cargo build --quiet --tests -p lectern
    exec unshare --map-root-user --net "$0" --private "$@"
fi
shift
ip link set lo up
ip link add dummy0 type dummy 2>/dev/null || ip link add dummy0 type veth peer name dummy1
for i in 1 2 3 4 5; do ip addr add "10.77.0.$i/24" dev dummy0; done
ip link set dummy0 up
[ ! -e /sys/class/net/dummy1 ] || ip link set dummy1 up
ip route add default dev dummy0
test=$(cargo test --offline --no-run -p lectern --test window --message-format=json 2>/dev/null |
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
TMPDIR="$work" /usr/bin/python3 tests/rust/fake_devices.py >"$work/devices" 2>&1 &
fakes=$!
system= broadway=
trap 'kill $x $fakes $system $broadway 2>/dev/null; rm -rf "$work"' EXIT
scripts/make-sample-library.sh "$work/books" >/dev/null
mkdir -m 700 "$work/run" "$work/run/system"
# a bus without services, so no portals or file system helpers are started
cat >"$work/bus.conf" <<EOF
<busconfig><type>session</type><listen>unix:dir=$work/run</listen><policy context="default">
<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
sed "s|unix:dir=$work/run|unix:path=$work/run/system/bus|" "$work/bus.conf" >"$work/system.conf"
dbus-daemon --config-file="$work/system.conf" --nofork &
system=$!
XDG_RUNTIME_DIR="$work/run" gtk4-broadwayd ":$n" >/dev/null 2>&1 &
broadway=$!
sleep 1
for _ in 1 2 3 4 5 6 7 8 9; do grep -q ready "$work/devices" || sleep 0.5; done
grep -q ready "$work/devices" || { cat "$work/devices"; exit 1; }
env -i PATH="$PATH" HOME="$work" LANG=C.UTF-8 TMPDIR="$work" DISPLAY=":$n" GDK_BACKEND=x11 XDG_RUNTIME_DIR="$work/run" \
    DBUS_SYSTEM_BUS_ADDRESS="unix:path=$work/run/system/bus" BROADWAY_DISPLAY=":$n" GSETTINGS_BACKEND=memory GSK_RENDERER=cairo ADW_DISABLE_PORTAL=1 GIO_USE_VFS=local GIO_USE_VOLUME_MONITOR=unix \
    GTK_A11Y=none LECTERN_NON_UNIQUE=1 LECTERN_AUDIO_SINK="fakesink sync=true async=true" \
    LECTERN_TEST_BOOKS="$work/books" RUST_BACKTRACE="${RUST_BACKTRACE:-0}" LECTERN_DEBUG="${LECTERN_DEBUG:-}" LECTERN_OWNTONE="$PWD/tests/rust/fake_owntone.py" \
    dbus-run-session --config-file="$work/bus.conf" -- "$test" "$@" || { cat "$work/devices"; exit 1; }
