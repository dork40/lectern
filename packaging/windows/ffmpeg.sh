#!/usr/bin/env bash
# FFmpeg with only the decoders m4b/m4a books need (AAC incl. HE and xHE, Apple Lossless).
# MSYS2's own build brings every codec there is, about 150 MB of them. Same version, so
# GStreamer's libav plugin works with either. Usage: ffmpeg.sh <out-dir>
set -euo pipefail
out=$(realpath -m "$1")
version=$(pacman -Q mingw-w64-ucrt-x86_64-ffmpeg | sed -E 's/.* ([0-9.]+)-.*/\1/')
[ -f "$out/$version.done" ] && exit 0
mkdir -p "$out/src" && cd "$out/src"
curl -fsSLO "https://ffmpeg.org/releases/ffmpeg-$version.tar.xz"
curl -fsSLO "https://ffmpeg.org/releases/ffmpeg-$version.tar.xz.asc"
tar xf "ffmpeg-$version.tar.xz" && cd "ffmpeg-$version"
./configure --prefix="$out" --bindir="$out/bin" --enable-shared --disable-static --disable-autodetect \
  --disable-programs --disable-doc --disable-network --disable-debug --disable-everything --disable-x86asm \
  --enable-decoder=aac,aac_latm,alac --enable-parser=aac,aac_latm >"$out/configure.log" || { tail -20 "$out/configure.log"; exit 1; }
make -j"$(nproc)" >"$out/make.log" 2>&1 || { tail -30 "$out/make.log"; exit 1; }
make install >>"$out/make.log" 2>&1
cp COPYING.LGPLv2.1 "$out/"
strip "$out"/bin/*.dll
echo "$version" >"$out/version"
touch "$out/$version.done"
