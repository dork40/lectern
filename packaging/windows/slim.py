"""Take out of the bundle what Lectern never uses. Usage: slim.py dist/Lectern build/windows/ffmpeg

1. FFmpeg becomes the small build made by ffmpeg.sh.
2. Picture loaders go, except the ones for WebP and SVG (GTK reads PNG and JPEG itself).
3. Libraries that only those needed go with them, and nothing else.
"""
import re
import shutil
import sys
from pathlib import Path

import pefile

bundle, ffmpeg = Path(sys.argv[1]), Path(sys.argv[2])
FFMPEG = re.compile(r"(avcodec|avformat|avfilter|avutil|avdevice|swresample|swscale|postproc)-\d+\.dll", re.I)
KEEP_LOADER = re.compile(r"webp|svg", re.I)


def size():
    return sum(f.stat().st_size for f in bundle.rglob("*") if f.is_file()) / 1e6


def imports(path):
    pe = pefile.PE(str(path), fast_load=True)
    pe.parse_data_directories([pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_IMPORT"],
                               pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT"]])
    entries = getattr(pe, "DIRECTORY_ENTRY_IMPORT", []) + getattr(pe, "DIRECTORY_ENTRY_DELAY_IMPORT", [])
    names = {e.dll.decode().casefold() for e in entries}
    pe.close()
    return names


def closure(names, graph):
    seen, todo = set(), list(names)
    while todo:
        n = todo.pop()
        if n in graph and n not in seen:
            seen.add(n)
            todo += graph[n]
    return seen


before = size()
files = {f.name.casefold(): f for f in bundle.rglob("*") if f.suffix.lower() in (".dll", ".pyd", ".exe")}
graph = {n: imports(f) for n, f in files.items()}

loaders = [f for n, f in files.items() if "loaders" in f.parts and not KEEP_LOADER.search(n)]
swapped = [n for n in files if FFMPEG.fullmatch(n)]
gone = {f.name.casefold() for f in loaders}
suspects = closure(gone | set(swapped), graph) - gone - set(swapped)

for n in swapped:
    new = ffmpeg / "bin" / files[n].name
    if not new.is_file():
        sys.exit(f"the small FFmpeg has no {n}: other version?")
    shutil.copy(new, files[n])
    graph[n] = imports(files[n])
for f in loaders:
    f.unlink()
    del graph[f.name.casefold()]
for cache in bundle.rglob("loaders.cache"):
    blocks = cache.read_text("utf-8").split("\n\n")
    names = {f.name for f in loaders}
    cache.write_text("\n\n".join(b for b in blocks if not any(n in b for n in names)), "utf-8")

needed = closure(set(graph) - suspects, graph)
for n in sorted(suspects - needed):
    files[n].unlink()
    print("  not needed:", files[n].name)
print(f"{before:.0f} MB -> {size():.0f} MB")
left = sorted((f for f in bundle.rglob("*") if f.is_file()), key=lambda f: -f.stat().st_size)
print("largest:", *(f"{f.stat().st_size / 1e6:6.1f} MB  {f.relative_to(bundle)}" for f in left[:25]), sep="\n  ")
