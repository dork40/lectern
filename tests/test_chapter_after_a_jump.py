"""Right after a jump GStreamer may still tell the old place. Seen on Windows: after "next chapter" on the
keyboard the player stayed on the chapter before, with its slider at the end, until the chapter after."""
from types import SimpleNamespace

import gi

gi.require_version("Gst", "1.0")
from gi.repository import Gst  # noqa: E402

from lectern.models import Book, Chapter, Track  # noqa: E402
from lectern.player import Player  # noqa: E402


class SlowPipeline:
    """Takes a jump, but goes on telling the old place."""

    def __init__(self, seconds):
        self.told, self.takes_it = seconds, True

    def query_position(self, _format):
        return True, int(self.told * Gst.SECOND)

    def seek(self, *_args):
        return self.takes_it

    def set_state(self, _state):
        pass


def playing(at):
    player = Player()
    player.book = Book(id=1, path="/b.m4b", kind="file", title="B", duration=900.0, tracks=[Track("/b.m4b", 900.0, 0.0, "B")],
                       chapters=[Chapter(f"Chapter {i + 1}", i * 300.0, (i + 1) * 300.0) for i in range(3)])
    player.pipeline = SlowPipeline(at)
    player._check_chapter(at)
    seen = []
    player.connect("chapter-changed", lambda p, _i: seen.append(p.chapter.title))      # what the player page does
    return player, seen


def test_the_new_chapter_is_shown_at_once():
    player, seen = playing(157.0)
    player.next_chapter()
    assert seen == ["Chapter 2"] and player.position == 300.0


def test_the_real_place_counts_once_it_is_there():
    player, seen = playing(157.0)
    player.next_chapter()
    player.pipeline.told = 300.2
    player._on_message(None, SimpleNamespace(type=Gst.MessageType.ASYNC_DONE))
    assert player.position == 300.2 and seen == ["Chapter 2"]


def test_a_refused_jump_changes_nothing():
    player, _seen = playing(157.0)
    player.pipeline.takes_it = False
    player._do_seek(400.0)
    assert player.position == 157.0
