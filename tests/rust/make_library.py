#!/usr/bin/env python3
"""Make up an audiobook library of a realistic size, always the same one.

    tests/rust/make_library.py DEST [books]

Four in ten books are one .m4b with chapters and a cover inside, three are folders of numbered .mp3
files with a folder.jpg, the rest are loose .mp3, .opus, .ogg and .flac files. The files are short, but
their tags are complete. Needs ffmpeg and mutagen.
"""
import os
import random
import shutil
import subprocess
import sys
from pathlib import Path

from mutagen.flac import FLAC
from mutagen.id3 import ID3, TALB, TIT2, TPE1, TRCK
from mutagen.mp4 import MP4, MP4Cover, MP4FreeForm
from mutagen.oggopus import OggOpus
from mutagen.oggvorbis import OggVorbis

FIRST = "Mara Jonah Ines Theo Penny Oskar Lena Ravi Noor Felix Ada Bram Cleo Dario Edda Finn".split()
LAST = "Ellison Pike Calloway Marsh Arden Lindqvist Okafor Brandt Moreau Sato Varga Quill".split()
ONE = "Quiet Hollow Silver Broken Distant Burning Hidden Last Paper Winter Salt Glass Iron Amber".split()
TWO = "Orbit Harbour Lantern River Orchard Signal Archive Garden Compass Station Mirror Tide".split()


def ff(*args):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *map(str, args)], check=True)


def main():
    dest = Path(sys.argv[1])
    books = int(sys.argv[2]) if len(sys.argv) > 2 else 400
    rnd = random.Random(7)
    dest.mkdir(parents=True)
    src = dest.parent / (dest.name + ".parts")
    src.mkdir()
    tone = ("-f", "lavfi", "-i", "sine=frequency=220:sample_rate=22050:duration=20", "-ac", "1")
    ff(*tone, "-c:a", "libmp3lame", "-b:a", "32k", src / "a.mp3")
    ff(*tone, "-c:a", "libmp3lame", "-q:a", "7", src / "v.mp3")
    ff(*tone, "-c:a", "libopus", "-b:a", "24k", src / "a.opus")
    ff(*tone, "-c:a", "libvorbis", src / "a.ogg")
    ff(*tone, "-c:a", "flac", src / "a.flac")
    marks = [";FFMETADATA1"]
    for i in range(12):
        marks += ["[CHAPTER]", "TIMEBASE=1/1000", f"START={i * 10000}", f"END={(i + 1) * 10000}", f"title=Chapter {i + 1}: {TWO[i]}"]
    (src / "marks").write_text("\n".join(marks))
    ff("-f", "lavfi", "-i", "sine=frequency=330:sample_rate=22050:duration=120", "-i", src / "marks", "-map_metadata", 1,
       "-map_chapters", 1, "-ac", 1, "-c:a", "aac", "-b:a", "32k", src / "a.m4b")
    for i in range(8):
        ff("-f", "lavfi", "-i", f"mandelbrot=s=1000x1000:end_pts=1:start_x=-0.74{i}6:start_y=0.13{i}8:start_scale=0.0{i + 2}",
           "-frames:v", 1, "-q:v", 3, src / f"{i}.jpg")
    covers = [(src / f"{i}.jpg").read_bytes() for i in range(8)]
    files = 0
    for n in range(books):
        author = f"{FIRST[n % len(FIRST)]} {LAST[(n // 3) % len(LAST)]}"
        title = f"The {ONE[n % len(ONE)]} {TWO[(n // len(ONE)) % len(TWO)]}" + (f" {n // 168 + 1}" if n >= 168 else "")
        home = dest / author
        home.mkdir(exist_ok=True)
        kind = n % 10
        if kind < 4:
            path = home / f"{title}.m4b"
            shutil.copy(src / "a.m4b", path)
            f = MP4(path)
            f["\xa9nam"] = f["\xa9alb"] = [title]
            f["\xa9ART"] = [author]
            f["\xa9nrt"] = [f"{FIRST[(n + 5) % 16]} {LAST[(n + 3) % 12]}"]
            f["\xa9day"] = [str(1990 + n % 35)]
            f["covr"] = [MP4Cover(covers[n % 8], MP4Cover.FORMAT_JPEG)]
            if n % 3 == 0:
                f["----:com.apple.iTunes:SERIES"] = [MP4FreeForm(f"{TWO[n % 12]} Cycle".encode())]
                f["----:com.apple.iTunes:SERIES-PART"] = [MP4FreeForm(str(n % 7 + 1).encode())]
            f.save()
            files += 1
        elif kind < 7:
            folder = home / f"{TWO[n % 12]} Cycle" / f"Book {n % 5 + 1} - {title}"
            folder.mkdir(parents=True)
            for i in range(rnd.randint(8, 26)):
                path = folder / f"{i + 1:02d} - Part {i + 1}.mp3"
                shutil.copy(src / ("v.mp3" if n % 2 else "a.mp3"), path)
                tags = ID3()
                tags.add(TIT2(encoding=3, text=f"Part {i + 1}"))
                tags.add(TALB(encoding=3, text=title))
                tags.add(TPE1(encoding=3, text=author))
                tags.add(TRCK(encoding=3, text=str(i + 1)))
                tags.save(path)
                files += 1
            (folder / "folder.jpg").write_bytes(covers[n % 8])
        else:
            ext, kind_of = {7: (".mp3", None), 8: (".opus", OggOpus), 9: ((".ogg", OggVorbis), (".flac", FLAC))[n % 2]}[kind]
            path = home / f"{title}{ext}"
            shutil.copy(src / f"a{ext}", path)
            if kind_of:
                f = kind_of(path)
                f["title"], f["artist"], f["album"] = title, author, title
                f["CHAPTER001"], f["CHAPTER001NAME"] = "00:00:00.000", "Start"
                f["CHAPTER002"], f["CHAPTER002NAME"] = "00:00:10.000", "Middle"
                f.save()
            files += 1
    # one book of ten hours to play
    ff("-f", "lavfi", "-i", "anoisesrc=r=22050:a=0.05:d=600", "-ac", 1, "-c:a", "aac", "-b:a", "48k", src / "n.m4a")
    (src / "list").write_text(f"file '{(src / 'n.m4a').resolve()}'\n" * 60)
    marks = [";FFMETADATA1", "title=A Very Long Night", "artist=Ada Quill"]
    for i in range(40):
        marks += ["[CHAPTER]", "TIMEBASE=1/1", f"START={i * 900}", f"END={(i + 1) * 900}", f"title=Chapter {i + 1}: {ONE[i % 14]}"]
    (src / "marks").write_text("\n".join(marks))
    ff("-f", "concat", "-safe", 0, "-i", src / "list", "-i", src / "marks", "-map", "0:a", "-map_metadata", 1, "-map_chapters", 1,
       "-c", "copy", dest / "A Very Long Night.m4b")
    shutil.rmtree(src)
    stamp = 1_700_000_000
    for i, p in enumerate(sorted(dest.rglob("*"))):
        os.utime(p, (stamp + i, stamp + i))
    print(f"{books + 1} books, {files + 1} audio files")


if __name__ == "__main__":
    main()
