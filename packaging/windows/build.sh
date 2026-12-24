#!/usr/bin/env bash
# Build the Windows program. Run in an MSYS2 "UCRT64" shell (see .github/workflows/windows.yml
# for the packages): packaging/windows/build.sh  ->  dist/Lectern/ and dist/Lectern-<version>-windows-x64.zip
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^VERSION = "\(.*\)"/\1/p' lectern/const.py)
export MINGW_PREFIX_WIN=$(cygpath -m "$MINGW_PREFIX")

mkdir -p build/windows
icons=()
for s in 16 20 24 32 40 48 64 128 256; do
  rsvg-convert -w $s -h $s data/icons/hicolor/scalable/apps/io.github.dork40.Lectern.svg -o build/windows/$s.png
  icons+=(build/windows/$s.png)
done
python packaging/windows/make_ico.py build/windows/lectern.ico "${icons[@]}"

env -u MSYSTEM python -m PyInstaller --noconfirm --clean --log-level WARN packaging/windows/lectern.spec
packaging/windows/ffmpeg.sh build/windows/ffmpeg
env -u MSYSTEM python packaging/windows/slim.py dist/Lectern build/windows/ffmpeg
env -u MSYSTEM python packaging/windows/notices.py dist/Lectern build/windows/ffmpeg
(cd dist && rm -f Lectern-*.zip && zip -qr9 "Lectern-$version-windows-x64.zip" Lectern)
du -sh dist/Lectern dist/*.zip
