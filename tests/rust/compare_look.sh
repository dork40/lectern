#!/bin/sh
# Screenshots of both versions with the same made-up books, and the number of pixels that differ.
#   tests/rust/compare_look.sh OUT-DIR      (needs Xvfb or Xvnc, ffmpeg and ImageMagick)
set -eu
out=$(realpath -m "$1")
cd "$(dirname "$0")/../.."
bin=${LECTERN_BIN:-$PWD/target/debug/lectern}
for look in "1100x760 grid" "380x700 list" "900x420 list" "1600x1000 grid"; do
    size=${look% *}
    export LECTERN_ON_X=1 LECTERN_WINDOW="$size" LECTERN_LIBRARY_VIEW="${look#* }"
    LECTERN_BIN= scripts/screenshots.sh "$out/$size/python" >/dev/null
    LECTERN_BIN="$bin" scripts/screenshots.sh "$out/$size/rust" >/dev/null
    for p in "$out/$size/python"/*.png; do
        name=$(basename "$p")
        n=$(magick compare -metric AE "$p" "$out/$size/rust/$name" null: 2>&1 || true)
        magick "$p" "$out/$size/rust/$name" +append "$out/$size/$name"
        echo "$size $name: ${n%% *} pixels differ"
    done
done
