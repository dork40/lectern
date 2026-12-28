#!/usr/bin/env python3
"""Write details and covers into copies of made-up audio files with both versions, and compare.

    tests/rust/compare_tags.py FOLDER [--show]       (FOLDER from make_odd_library.py; needs ffmpeg and mutagen)

For every file and change: both versions read the same afterwards, tags nobody asked to change are the same as before,
and ffmpeg finds the same sound, packet for packet.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(HERE))
import mutagen  # noqa: E402
from mutagen.id3 import ID3  # noqa: E402

from lectern import metadata  # noqa: E402
from lectern.const import AUDIO_EXTS  # noqa: E402

TOOL = os.environ.get("LECTERN_TOOL") or HERE / "target/debug/lectern-tool"
FIELDS = {"title": "Ein Titel ☃", "author": "Jörg Ünal", "narrator": "Sam Reed", "series": "Lange Reihe", "series_index": "2.5",
          "year": "2019"}


def picture(ending):
    codec = {"jpg": "mjpeg", "png": "png"}[ending]
    return subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "mandelbrot=size=300x300", "-frames:v", "1", "-c:v", codec,
                           "-f", "image2pipe", "-"], capture_output=True, check=True).stdout


JPG, PNG = picture("jpg"), picture("png")
CHANGES = (
    ("one field", {"title": "Neu"}, False, None),
    ("all, one file", FIELDS, True, None),
    ("all, part of a book", FIELDS, False, None),
    ("long text", {"author": "Ä" * 40000}, False, None),
    ("jpeg", {}, False, (JPG, "image/jpeg")),
    ("png", {}, False, (PNG, "image/png")),
)


def sound(path):
    r = subprocess.run(["ffmpeg", "-v", "quiet", "-i", path, "-map", "0:a", "-c", "copy", "-f", "framemd5", "-"],
                       capture_output=True, text=True)
    # length, size and checksum of each packet. Not the time: with a cover in an MP3 ffmpeg counts from another start
    return [line.split(",")[3:6] for line in r.stdout.splitlines() if not line.startswith("#")]


def everything(path):
    """All tags mutagen knows, as text."""
    try:
        f = mutagen.File(path)
        tags = ID3(path) if str(path).endswith(".mp3") else f.tags
    except Exception:  # noqa: BLE001
        return {}
    if tags is None:
        return {}
    out = {str(k).lower(): repr(tags[k]) for k in tags.keys()}
    if hasattr(f, "pictures"):
        out["pictures"] = repr([(p.type, p.mime, p.data) for p in f.pictures])
    return out


TOUCHED = ("talb", "tit2", "tpe1", "tdrc", "txxx:narrator", "txxx:series", "txxx:series-part", "apic", "\xa9alb", "\xa9nam", "\xa9art",
           "aart", "\xa9nrt", "\xa9day", "----:com.apple.itunes:series", "covr", "album", "title", "artist", "narrator", "date", "series",
           "metadata_block_picture", "pictures")


def main():
    show = "--show" in sys.argv
    folder = Path(sys.argv[1])
    work = Path(tempfile.mkdtemp(prefix="lectern-tags-"))
    count = refused = bad = ignored = 0
    for f in sorted(p for p in folder.rglob("*") if p.suffix.lower() in AUDIO_EXTS and p.is_file() and not p.is_symlink()):
        for name, fields, single, cover in CHANGES:
            a, b = work / f"python{f.suffix}", work / f"rust{f.suffix}"
            shutil.copy(f, a)
            shutil.copy(f, b)
            problem = []
            try:
                if fields:
                    metadata.write_tags(str(a), fields, single_file=single)
                if cover:
                    metadata.embed_cover(str(a), *cover)
                python = None
            except Exception as e:  # noqa: BLE001
                python = f"{type(e).__name__}: {e}"
            change = {"fields": fields, "single": single}
            if cover:
                (work / "cover").write_bytes(cover[0])
                change |= {"cover": str(work / "cover"), "mime": cover[1]}
            r = subprocess.run([TOOL, "write", b, json.dumps(change, ensure_ascii=False)], capture_output=True, text=True)
            count += 1
            if r.returncode:
                refused += 1
                if b.read_bytes() != f.read_bytes():
                    problem.append("refused, but the file changed")
                if python is None:
                    problem.append(f"only Rust refuses: {r.stderr.strip()[:90]}")
            elif python is None:
                x, y = metadata.read_file(str(a)), metadata.read_file(str(b))
                for key, field in (("series", "series"), ("narrator", "narrator")):
                    if fields.get(field) and x.tags.get(key) != fields[field] == y.tags.get(key):
                        # another program's "Series" beside "SERIES": the Python version goes on reading the old one
                        ignored += 1
                        x.tags[key] = y.tags[key]
                for key in ("duration", "tags", "chapters", "cover"):
                    if getattr(x, key) != getattr(y, key):
                        problem.append(f"{key}: {str(getattr(x, key))[:150]} | {str(getattr(y, key))[:150]}")
            if not r.returncode:
                old, new = everything(f), everything(b)
                lost = [k for k in old if not k.startswith(TOUCHED) and old[k] != new.get(k)]
                if lost:
                    problem.append(f"other tags changed: {lost}")
                if sound(f) != sound(b):
                    problem.append("other sound")
            if [p for p in work.iterdir() if "lectern-new" in p.name]:
                problem.append("a file was left behind")
            if problem:
                bad += 1
                print(f"{f.relative_to(folder)}, {name}: {'; '.join(problem)}" if show else "a difference")
            elif show and r.returncode:
                print(f"  both refuse {f.relative_to(folder)}, {name}: {r.stderr.strip()[:80]}")
    shutil.rmtree(work)
    print(f"{count} changes, {refused} refused, {bad} with differences, "
          f"{ignored} not shown afterwards by the Python version")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
