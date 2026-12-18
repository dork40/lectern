"""The scanner takes the embedded cover from the tag read it already did."""
import shutil
import subprocess

import pytest
from mutagen.flac import FLAC, Picture

from lectern import metadata, scanner

pytestmark = pytest.mark.skipif(not shutil.which("ffmpeg"), reason="needs ffmpeg")


def _flac(path, cover=b"\x89PNG fake"):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono",
                    "-t", "0.2", str(path)], check=True)
    if cover:
        f = FLAC(path)
        p = Picture()
        p.type, p.mime, p.data = 3, "image/png", cover
        f.add_picture(p)
        f.save()
    return str(path)


def test_read_file_keeps_cover_same_as_extract(tmp_path):
    path = _flac(tmp_path / "a.flac")
    info = metadata.read_file(path)
    assert info.has_cover
    assert info.cover == metadata.extract_cover(path) == (b"\x89PNG fake", "image/png")


def test_no_cover(tmp_path):
    info = metadata.read_file(_flac(tmp_path / "a.flac", cover=None))
    assert not info.has_cover and info.cover is None


def test_find_cover_does_not_reopen(tmp_path, monkeypatch):
    path = _flac(tmp_path / "book.flac")
    infos = [metadata.read_file(path), metadata.read_file(path)]
    scanner._keep_first_cover(infos)
    assert infos[0].cover and infos[1].cover is None
    monkeypatch.setattr(metadata, "extract_cover", lambda p: pytest.fail("reopened file"))
    monkeypatch.setattr(scanner, "cover_cache_path", lambda key, ext: str(tmp_path / "c" / ("x" + ext)))

    c = type("C", (), {"kind": "file", "path": path, "files": [path], "exclusive_dir": False})
    out = scanner._find_cover(c, infos)
    assert out["cover_source"] == "embedded"
    assert open(out["cover_path"], "rb").read() == b"\x89PNG fake"
