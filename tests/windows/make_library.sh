#!/usr/bin/env bash
# The made-up library for tests/windows/drive.py: the sample library plus awkward names.
# Usage: make_library.sh <dest-dir>
set -euo pipefail
dest=${1:?}
"$(dirname "$0")/../../scripts/make-sample-library.sh" "$dest"
mkdir -p "$dest/Zoë Łukasz/Straße nach Süden"
ffmpeg -loglevel error -y -i "$dest/Mara Ellison/The Quiet Orbit.m4b" -map 0:a -c copy -metadata title="Straße nach Süden" \
  -metadata artist="Zoë Łukasz" -metadata album="Straße nach Süden" "$dest/Zoë Łukasz/Straße nach Süden/Straße nach Süden – 夜 (1).m4b"
mkdir -p "$dest/Ирина Лес/Тихий берег"
for i in 1 2; do
  ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=$((300 + i * 50)):duration=20" -c:a libmp3lame -b:a 64k \
    "$dest/Ирина Лес/Тихий берег/0$i Глава.mp3"
done
