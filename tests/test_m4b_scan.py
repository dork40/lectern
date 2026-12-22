"""Real .m4b files (made by ffmpeg) through the scanner: both chapter layouts and the MP4 cover."""
import shutil
import subprocess

import pytest
from mutagen.mp4 import MP4, MP4Cover

from lectern import metadata, scanner

pytestmark = pytest.mark.skipif(not shutil.which("ffmpeg"), reason="needs ffmpeg")

CHAPTERS = [(0.0, "Opening"), (1.5, "Über den Fluß"), (3.25, "The End")]
PNG, JPEG = b"\x89PNG fake", b"\xff\xd8\xff fake"


def _m4b(path, chapters=CHAPTERS, *args):
    ends = [start for start, _ in chapters[1:]] + [5.0]
    meta = path.with_suffix(".txt")
    meta.write_text(";FFMETADATA1\ntitle=The Book\nartist=An Author\n" + "".join(
        f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={int(start * 1000)}\nEND={int(end * 1000)}\ntitle={title}\n"
        for (start, title), end in zip(chapters, ends)), encoding="utf-8")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono", "-i", str(meta),
                    "-map", "0:a", "-map_metadata", "1", "-map_chapters", "1", "-t", "5", "-c:a", "aac",
                    *args, str(path)], check=True)
    meta.unlink()
    return str(path)


def _covers(path, *covers):
    f = MP4(path)
    f.tags["covr"] = [MP4Cover(data, imageformat=fmt) for data, fmt in covers]
    f.save()


def _scan(root):
    return [scanner.build_book(c) for c in scanner.discover(root)]


def _same(chapters, expected):
    assert [title for _, title in chapters] == [title for _, title in expected]
    assert [start for start, _ in chapters] == pytest.approx([start for start, _ in expected], abs=0.01)


def test_nero_chapters(tmp_path, monkeypatch):
    path = _m4b(tmp_path / "book.m4b")
    monkeypatch.setattr(metadata, "read_qt_chapters", lambda p: pytest.fail("the chapter list was enough"))
    _same(metadata.read_file(path).chapters, CHAPTERS)


def test_quicktime_chapter_track(tmp_path):
    path = _m4b(tmp_path / "book.m4b", CHAPTERS, "-movflags", "disable_chpl")
    assert not MP4(path).chapters                   # only the text track is left
    _same(metadata.read_file(path).chapters, CHAPTERS)


def test_no_chapters_is_one_chapter_named_after_the_book(tmp_path):
    _m4b(tmp_path / "book.m4b", [])
    [book] = _scan(tmp_path)
    assert [(c.title, c.start) for c in book["chapters"]] == [("The Book", 0.0)]
    assert book["chapters"][0].end == book["duration"] == pytest.approx(5, abs=0.3)


@pytest.mark.parametrize("args", [(), ("-movflags", "disable_chpl")], ids=["nero", "quicktime"])
def test_scanned_book(tmp_path, args):
    _m4b(tmp_path / "book.m4b", CHAPTERS, *args)
    [book] = _scan(tmp_path)
    assert (book["title"], book["author"], book["kind"]) == ("The Book", "An Author", "file")
    chapters = book["chapters"]
    _same([(c.start, c.title) for c in chapters], CHAPTERS)
    assert [c.end for c in chapters] == [c.start for c in chapters[1:]] + [book["duration"]]


def test_two_m4b_in_a_folder_are_two_books(tmp_path):
    for name in ("Part 1.m4b", "Part 2.m4b"):
        _m4b(tmp_path / name)
    assert [len(b["chapters"]) for b in _scan(tmp_path)] == [3, 3]


@pytest.mark.parametrize("data,fmt,mime", [(PNG, MP4Cover.FORMAT_PNG, "image/png"),
                                           (JPEG, MP4Cover.FORMAT_JPEG, "image/jpeg")])
def test_cover(tmp_path, data, fmt, mime):
    path = _m4b(tmp_path / "book.m4b")
    assert not metadata.read_file(path).has_cover
    _covers(path, (data, fmt), (b"the back", MP4Cover.FORMAT_JPEG))
    info = metadata.read_file(path)
    assert info.has_cover and info.cover == metadata.extract_cover(path) == (data, mime)
    _same(info.chapters, CHAPTERS)                  # still found after the tags grew


def test_scanned_cover_and_embed(tmp_path, monkeypatch):
    path = _m4b(tmp_path / "book.m4b")
    metadata.embed_cover(path, PNG, "image/png")
    monkeypatch.setattr(scanner, "cover_cache_path", lambda key, ext=".jpg": str(tmp_path / "covers" / ("x" + ext)))
    monkeypatch.setattr(metadata, "extract_cover", lambda p: pytest.fail("reopened the file"))
    [book] = _scan(tmp_path)
    assert book["cover_source"] == "embedded" and book["cover_path"].endswith(".png")
    with open(book["cover_path"], "rb") as f:
        assert f.read() == PNG
