"""The library started scrolled down a bit: the window looks for a place for the focus when it opens and when
the books are built again after the first scan, and the page scrolled there."""
import time
from types import SimpleNamespace

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import GLib  # noqa: E402

from lectern.ui.library import LibraryPage  # noqa: E402


class Viewport:
    follows = True

    def set_scroll_to_focus(self, on):
        self.follows = on


def wait(seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        GLib.MainContext.default().iteration(False)
        time.sleep(0.01)


def test_the_page_holds_still_then_follows_the_keyboard_again():
    viewport = Viewport()
    page = SimpleNamespace(_still=0, scroller=SimpleNamespace(get_child=lambda: viewport))
    LibraryPage._hold_still(page)
    wait(0.6)
    LibraryPage._hold_still(page)       # built again: a second from now on
    wait(0.6)
    assert not viewport.follows
    wait(0.7)
    assert viewport.follows and page._still == 0
