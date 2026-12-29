#!/usr/bin/env python3
"""Make up a small library of awkward files: old and mixed tags, strange encodings, damaged files, odd names.

    tests/rust/make_odd_library.py DEST        (needs ffmpeg and mutagen)
"""
import base64
import struct
import subprocess
import sys
from pathlib import Path

from mutagen.flac import FLAC, Picture
from mutagen.id3 import APIC, CHAP, CTOC, ID3, TALB, TCOM, TDRC, TIT2, TPE1, TPE2, TXXX, TYER
from mutagen.mp4 import MP4, MP4Cover, MP4FreeForm
from mutagen.oggopus import OggOpus
from mutagen.oggvorbis import OggVorbis

JPG = b"\xff\xd8\xff\xe0" + b"picture" * 400
PNG = b"\x89PNG\r\n\x1a\n" + b"picture" * 300


def ff(*args):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *map(str, args)], check=True)


def tone(path, *args, seconds=7.3, rate=44100, ch=2):
    ff("-f", "lavfi", "-i", f"sine=frequency=300:sample_rate={rate}:duration={seconds}", "-ac", ch, *args, path)


def frame(name, body, flags=0):
    return name + struct.pack(">IH", len(body), flags) + body


def safe(n):
    return bytes((n >> s) & 0x7F for s in (21, 14, 7, 0))


def tag(version, body, flags=0):
    return b"ID3" + bytes([version, 0, flags]) + safe(len(body)) + body


def main():
    d = Path(sys.argv[1])
    d.mkdir(parents=True)
    raw = d / "raw.mp3"
    tone(raw, "-c:a", "libmp3lame", "-b:a", "64k", "-id3v2_version", 0, "-write_xing", 0)
    plain = raw.read_bytes()
    raw.unlink()

    # --- MP3: lengths
    x = d / "Lengths"
    x.mkdir()
    for name, args in {"cbr": ("-b:a", "96k"), "vbr": ("-q:a", 6), "abr": ("-b:a", "80k", "-abr", 1), "mono": ("-b:a", "32k", "-ac", 1),
                       "low rate": ("-b:a", "24k", "-ar", 16000), "very low rate": ("-b:a", "16k", "-ar", 8000, "-ac", 1),
                       "no xing": ("-b:a", "64k", "-write_xing", 0), "48k": ("-ar", 48000, "-q:a", 2)}.items():
        tone(x / f"{name}.mp3", "-c:a", "libmp3lame", *args)
    lame = bytearray(plain[:36 + 0])                 # a frame with a header as LAME writes it
    head = b"Xing" + struct.pack(">III", 3, 200, 90000) + b"LAME3.100 " + b"\x04\xc3" + bytes(9) + b"\x24\x05\x7b" + bytes(12)
    (x / "lame.mp3").write_bytes((bytes(lame) + head).ljust(208, b"\0") + plain)
    head = b"Info" + struct.pack(">I", 1) + struct.pack(">I", 300) + b"LAME3.90 (alpha)" + bytes(30)
    (x / "lame alpha.mp3").write_bytes((bytes(lame) + head).ljust(208, b"\0") + plain)
    vbri = b"VBRI" + struct.pack(">HHHIIHHHH", 1, 0, 75, 80000, 250, 4, 1, 2, 60) + bytes(8)
    (x / "vbri.mp3").write_bytes((plain[:36] + vbri).ljust(208, b"\0") + plain)
    (x / "junk first.mp3").write_bytes(b"\xff\xe0junk\xff\xfb" * 40 + bytes(3000) + plain)
    (x / "truncated.mp3").write_bytes(plain[:700])
    (x / "empty.mp3").write_bytes(b"")
    (x / "zeros.mp3").write_bytes(bytes(5000))
    (x / "text.mp3").write_bytes(b"this is no audio at all\n" * 50)

    # --- MP3: tags
    t = d / "Tags"
    t.mkdir()
    utf16 = "\ufeffZwölf ☃".encode("utf-16-le")
    old = b"".join(n + struct.pack(">I", len(b))[1:] + b for n, b in (
        (b"TT2", b"\0Old Title\0"), (b"TAL", b"\x01" + utf16 + b"\0\0"), (b"TP1", b"\0Old Author"), (b"TYE", b"\0" + b"1987"),
        (b"TXX", b"\0Narrator\0Old Voice"), (b"PIC", b"\0PNG\x03desc\0" + PNG), (b"MVN", b"\0A Series"), (b"MVI", b"\0" + b"4/9")))
    (t / "v22.mp3").write_bytes(tag(2, old) + plain)
    body = (frame(b"TIT2", b"\x01" + "No mark".encode("utf-16-le") + b"\0\0") + frame(b"TALB", b"\x02" + "Big".encode("utf-16-be"))
            + frame(b"TPE1", b"\0J\xf6rg M\0\0\0\0") + frame(b"TYER", b"\0" + b"2004") + frame(b"TDAT", b"\0" + b"3112")
            + frame(b"TXXX", b"\x03series\0Saga \xc3\xa9") + frame(b"TXXX", b"\0SERIES-PART\0" + b"2.5") + frame(b"TCOM", b"\x03\xff\xfe broken")
            + frame(b"TIT2", b"\0Second") + frame(b"APIC", b"\0image/jpeg\0\x04back\0" + PNG) + frame(b"APIC", b"\0image/jpeg\0\x03\0" + JPG) + bytes(60))
    (t / "v23 mixed.mp3").write_bytes(tag(3, body) + plain)
    body = frame(b"TIT2", b"\x03Sizes as iTunes") + frame(b"TALB", b"\x03" + b"A" * 200) + frame(b"TPE1", b"\x03Someone\0Another")
    (t / "v24 plain sizes.mp3").write_bytes(tag(4, body) + plain)
    body = b"TIT2" + safe(11) + b"\0\0" + b"\x03Protected\xff"[:11] + b"TDRC" + safe(11) + b"\0\0" + b"\x032011-04-05"
    (t / "v24.mp3").write_bytes(tag(4, body) + plain)
    body = frame(b"TIT2", b"\x01\xff\xfeA\0B\0").replace(b"\xff\xfe", b"\xff\0\xfe")
    body = body[:4] + struct.pack(">I", len(body) - 10 - 1) + body[8:]
    (t / "unsynch.mp3").write_bytes(tag(3, body, 0x80) + plain)
    (t / "cut tag.mp3").write_bytes(b"ID3\x03\0\0" + safe(900000) + b"TIT2")
    (t / "bad flags.mp3").write_bytes(tag(3, frame(b"TIT2", b"\0X"), 0x08) + plain)
    (t / "two tags.mp3").write_bytes(tag(3, frame(b"TIT2", b"\0First")) + tag(3, frame(b"TIT2", b"\0Next")) + plain)
    v1 = b"TAG" + b"One Title".ljust(30, b"\0") + b"One Author".ljust(30) + b"One Album".ljust(30, b"\0") + b"1999" + bytes(28) + b"\0\x07\x15"
    (t / "v1 only.mp3").write_bytes(plain + v1)
    (t / "v1 fills in.mp3").write_bytes(tag(3, frame(b"TIT2", b"\0New Title")) + plain + v1)
    (t / "v25.mp3").write_bytes(tag(5, frame(b"TIT2", b"\0X")) + plain)
    (t / "flac inside.mp3").write_bytes(b"fLaC" + bytes(100))

    c = d / "Marks.mp3"
    c.write_bytes(plain)
    f = ID3()
    f.add(TIT2(encoding=1, text="Marks: A Subtitle (The Long Cycle, Book 7)"))
    f.add(TPE1(encoding=3, text="Ünal Şahin"))
    f.add(TPE2(encoding=3, text="Band"))
    f.add(TCOM(encoding=3, text="Voice Actor"))
    f.add(TDRC(encoding=3, text="2020-01-02"))
    f.add(CTOC(element_id="toc", flags=3, child_element_ids=["b", "a"], sub_frames=[]))
    for i, (s, n) in enumerate(((0, "Start"), (2500, ""), (4100, "Drei ☃"))):
        f.add(CHAP(element_id=f"c{2 - i}", start_time=s, end_time=s + 1000, sub_frames=[TIT2(encoding=(0, 1, 3)[i], text=n)] if n else []))
    f.save(c)

    # --- grouping by album, and a second book in the same folder
    g = d / "Grüße Straße" / "Mixed"
    g.mkdir(parents=True)
    for name, album in (("Alpha", "First STRASSE"), ("Beta", "First Straße"), ("Gamma", "Other"), ("Delta", "Other"), ("Lonely", "")):
        p = g / f"{name}.mp3"
        p.write_bytes(plain + name.encode())
        f = ID3()
        if album:
            f.add(TALB(encoding=3, text=album))
        f.add(TIT2(encoding=3, text=name))
        f.save(p)
    (g / "gamma art.jpg").write_bytes(JPG)

    # --- discs, numbers beyond ten, a chapters file, images
    b = d / "Nora Vance" / "Harbour" / "Book 3 - The Long Way (2012) [Unabridged]"
    for disc in ("CD 1", "CD 2", "CD 10"):
        (b / disc).mkdir(parents=True)
        for i in (1, 2, 10):
            (b / disc / f"{i} - part_{i}.mp3").write_bytes(plain + disc.encode() * i)
    (b / "scan of the poster.PNG").write_bytes(PNG)
    s = d / "Single" / "Audiobooks"
    s.mkdir(parents=True)
    tone(s / "Iris Bo - Sea Songs - Tides (Narrated by Al Dunn).mp3", "-c:a", "libmp3lame", "-b:a", "64k", seconds=8)
    (s / "Chapters.TXT").write_bytes(b"\xef\xbb\xbf0:00 One\r\n0:03.5 Two \xe2\x98\x83\r\nnot a line\r\n0:05 Three\r\n")
    (s / "small.jpg").write_bytes(JPG[:900])
    (s / "large.webp").write_bytes(JPG)
    (d / "Single" / ".hidden").mkdir()
    (d / "Single" / ".hidden" / "x.mp3").write_bytes(plain)
    (d / "Single" / "link to a folder").symlink_to(b)
    (d / "Single" / "gone.mp3").symlink_to(d / "nowhere.mp3")
    n = d / "Numbers"
    n.mkdir()
    for i in range(1, 7):
        tone(n / f"Dune Part {i}.ogg", "-c:a", "libvorbis", seconds=1 + i / 3)
    (d / "03 Third Thing.mp3").write_bytes(plain)
    (d / "Vol. 2 - Second_Thing (read by Bo).mp3").write_bytes(plain)

    # --- FLAC, Ogg
    p = d / "Pictures.flac"
    tone(p, "-c:a", "flac")
    f = FLAC(p)
    f["TITLE"], f["Artist"], f["date"], f["performer"] = " Pictures ", ["A", "B"], "2001-02-03", "Reader"
    f["CHAPTER01"], f["CHAPTER01NAME"], f["CHAPTER02"] = "00:00:01.000", "Late start", "00:00:03,5"
    for kind, data, mime in ((4, PNG, "image/png"), (3, JPG, "image/jpeg")):
        pic = Picture()
        pic.type, pic.mime, pic.data, pic.desc = kind, mime, data, "ü"
        f.add_picture(pic)
    f.save()
    with_tag = p.read_bytes()
    (d / "Behind a tag.flac").write_bytes(tag(3, frame(b"TIT2", b"\0Ignored")) + with_tag)
    (d / "Cut.flac").write_bytes(with_tag[:60])
    for name, codec, kind in (("Opus.opus", "libopus", OggOpus), ("Vorbis.ogg", "libvorbis", OggVorbis), ("Other Ending.oga", "libvorbis", OggVorbis)):
        p = d / name
        tone(p, "-c:a", codec, rate=48000)
        f = kind(p)
        f["title"], f["ALBUM ARTIST"], f["grouping"], f["series-part"] = name, "Both", "Row", "1"
        pic = Picture()
        pic.type, pic.mime, pic.data = 3, "image/png", PNG * 30        # a comment over several pages
        f["metadata_block_picture"] = [base64.b64encode(pic.write()).decode()]
        f.save()
    data = (d / "Vorbis.ogg").read_bytes()
    (d / "Cut.ogg").write_bytes(data[:-3000])
    (d / "Two streams.ogg").write_bytes(data + (d / "Opus.opus").read_bytes())
    tone(d / "Speex or so.ogg", "-c:a", "flac", "-f", "ogg")
    tone(d / "Really Speex.ogg", "-c:a", "libspeex", "-metadata", "title=Spoken", "-metadata", "artist=Sam", "-f", "ogg", rate=16000, ch=1)
    tone(d / "Raw AAC.m4a", "-c:a", "aac", "-f", "adts")       # no tags and no length for either version

    # --- MP4
    marks = d / "marks"
    marks.write_text(";FFMETADATA1\n" + "".join(f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 2000}\nEND={i * 2000 + 2000}\ntitle=Teil {i + 1} ☃\n" for i in range(4)))
    m = d / "M4B"
    m.mkdir()
    both = m / "Both lists.m4b"
    ff("-f", "lavfi", "-i", "sine=frequency=300:duration=8.4", "-i", marks, "-map_metadata", 1, "-map_chapters", 1, "-c:a", "aac", both)
    ff("-i", both, "-c", "copy", "-movflags", "+faststart", m / "Index first.m4b")
    marks.unlink()
    whole = both.read_bytes()
    (m / "Track only.m4b").write_bytes(whole.replace(b"chpl", b"xhpl"))
    (m / "No marks.m4b").write_bytes(whole.replace(b"chpl", b"xhpl").replace(b"chap", b"xhap"))
    (m / "Cut.m4b").write_bytes(whole[:-200])
    (m / "Fragment.m4a").write_bytes(whole[:3000])
    p = m / "Full tags.m4b"
    p.write_bytes(whole)
    f = MP4(p)
    f["\xa9nam"], f["\xa9alb"], f["\xa9ART"], f["aART"], f["\xa9wrt"] = ["Chapter Name", "x"], "Real Title, Part 2", "Ann", "Anna", "Reader"
    f["\xa9day"], f["\xa9mvn"], f["\xa9mvi"] = "2015-06-07T00:00:00Z", "Movement", [12]
    f["----:com.apple.iTunes:series-part"] = [MP4FreeForm(b"3.5")]
    f["covr"] = [MP4Cover(PNG, MP4Cover.FORMAT_PNG), MP4Cover(JPG, MP4Cover.FORMAT_JPEG)]
    f.save()
    tone(m / "Lossless.m4a", "-c:a", "alac", rate=22050, ch=1)
    ff("-i", both, "-c", "copy", "-movflags", "+faststart+empty_moov+default_base_moof+frag_keyframe", m / "In pieces.m4a")
    (m / "mp3 in truth.m4b").write_bytes(tag(3, frame(b"TIT2", b"\0Disguised")) + plain)


if __name__ == "__main__":
    main()
