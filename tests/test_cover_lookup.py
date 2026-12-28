"""Looking for a cover beside a book stays cheap in a folder with many books."""
import os
from pathlib import Path

import pytest

from lectern import metadata


def test_only_images_are_looked_at(tmp_path, monkeypatch):
    for n in range(50):
        (tmp_path / f"Book {n}.m4b").write_bytes(b"x")
    (tmp_path / "Book 7.jpg").write_bytes(b"x")
    looked = []
    for name in ("stat", "is_file"):
        real = getattr(Path, name)
        monkeypatch.setattr(Path, name, lambda self, *a, _real=real, **k: looked.append(self.name) or _real(self, *a, **k))
    assert metadata.find_local_cover(tmp_path, "Book 7", exclusive=False) == str(tmp_path / "Book 7.jpg")
    assert set(looked) <= {"Book 7.jpg"}


@pytest.mark.parametrize("names,stem,exclusive,want", [
    (["Winter.JPG", "cover.png"], "winter", True, "Winter.JPG"),
    (["back.jpg", "Cover.PNG"], "Winter", True, "Cover.PNG"),
    (["back.jpg", "front cover.jpg"], "Winter", True, "front cover.jpg"),
    (["small.jpg", "the big one.jpg"], "Winter", True, "the big one.jpg"),
    (["cover.jpg"], "Winter", False, None),
    (["notes.txt", ".jpg"], "Winter", True, None),
])
def test_which_image_is_taken(tmp_path, names, stem, exclusive, want):
    for name in names:
        (tmp_path / name).write_bytes(b"x" * len(name))
    os.mkdir(tmp_path / "scans.jpg")                 # a folder is no cover
    (tmp_path / "gone.jpg").symlink_to(tmp_path / "nowhere.jpg")
    (tmp_path / "Winter.m4b").write_bytes(b"x")
    found = metadata.find_local_cover(tmp_path, stem, exclusive)
    assert found == (str(tmp_path / want) if want else None)


def test_missing_folder(tmp_path):
    assert metadata.find_local_cover(tmp_path / "none") is None
