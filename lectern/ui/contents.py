"""The table of contents: chapters and bookmarks of one book in a single switchable list.

Used beside the player on wide windows and on the book page.
"""
from gi.repository import Adw, GLib, Gtk

from ..util import format_time
from .bookmarks import BookmarkList

DONE, CURRENT, AHEAD = "done", "current", "ahead"


def chapter_state(index, current):
    """Where a chapter lies relative to the listening position (current = -1: not started)."""
    if current < 0 or index > current:
        return AHEAD
    return CURRENT if index == current else DONE


class ChapterRow(Gtk.ListBoxRow):
    def __init__(self, number, chapter):
        super().__init__(css_classes=["chapter-row"])
        self.chapter = chapter
        self.state = None
        box = Gtk.Box(spacing=10)
        self.number = Gtk.Label(label=str(number), css_classes=["numeric", "chapter-number"], width_chars=3, xalign=1)
        self.mark = Gtk.Image(icon_name="media-playback-start-symbolic", pixel_size=14, css_classes=["accent"])
        self.lead = Gtk.Stack(hhomogeneous=True)
        self.lead.add_named(self.number, "number")
        self.lead.add_named(self.mark, "mark")
        self.mark.set_halign(Gtk.Align.END)
        box.append(self.lead)
        box.append(Gtk.Label(label=chapter.title, xalign=0, hexpand=True, ellipsize=3, max_width_chars=1,
                             tooltip_text=chapter.title))
        box.append(Gtk.Label(label=format_time(chapter.duration), css_classes=["numeric", "quiet"]))
        self.set_child(box)
        self.set_state(AHEAD)

    def set_state(self, state):
        if state == self.state:
            return
        self.state = state
        self.lead.set_visible_child_name("mark" if state == CURRENT else "number")
        for css, on in (("current-chapter", state == CURRENT), ("heard-chapter", state == DONE)):
            (self.add_css_class if on else self.remove_css_class)(css)


class ChapterList(Gtk.ListBox):
    """on_open(chapter) when a row is clicked."""

    def __init__(self, on_open):
        super().__init__(css_classes=["contents-list"], selection_mode=Gtk.SelectionMode.NONE)
        self.rows = []
        self.current = None
        self.connect("row-activated", lambda _lb, row: on_open(row.chapter))

    def fill(self, chapters):
        self.remove_all()
        self.current = None
        self.rows = [ChapterRow(i + 1, c) for i, c in enumerate(chapters)]
        for row in self.rows:
            self.append(row)

    def set_current(self, index):
        if index == self.current:
            return
        self.current = index
        for i, row in enumerate(self.rows):
            row.set_state(chapter_state(i, index))

    def reveal_current(self, scroller):
        """Scroll so the current chapter sits near the top, with a little of what came before."""
        if self.current is None or not 0 <= self.current < len(self.rows):
            return
        ok, rect = self.rows[self.current].compute_bounds(self)
        if ok:
            scroller.get_vadjustment().set_value(max(0, rect.get_y() - 2 * rect.get_height()))


class ContentsPanel(Gtk.Box):
    """Chapters | Bookmarks. Fills itself when first shown, so hidden panels cost nothing."""

    def __init__(self, app, on_open, scrolls=True):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=8, css_classes=["contents"])
        self.app = app
        self.book = None
        self._stale = False
        self._current = -1
        self.tabs = Adw.ToggleGroup(css_classes=["round"], halign=Gtk.Align.START)
        self.tab_chapters = Adw.Toggle(name="chapters", label="Chapters")
        self.tab_marks = Adw.Toggle(name="bookmarks", label="Bookmarks")
        self.tabs.add(self.tab_chapters)
        self.tabs.add(self.tab_marks)
        self.tabs.connect("notify::active-name", lambda *_: self.stack.set_visible_child_name(
            self.tabs.get_active_name() or "chapters"))
        self.append(self.tabs)
        self.chapters = ChapterList(on_open)
        self.marks_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.marks = None
        self.stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE, transition_duration=140,
                               vhomogeneous=scrolls)
        self.scroller = None
        if scrolls:
            self.scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True,
                                               child=self.chapters)
            self.stack.add_named(self.scroller, "chapters")
            self.stack.add_named(Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True,
                                                    child=self.marks_box), "bookmarks")
        else:
            self.stack.add_named(self.chapters, "chapters")
            self.stack.add_named(self.marks_box, "bookmarks")
        self.append(self.stack)
        self.connect("map", lambda *_: self._refresh())

    def set_book(self, book):
        self.book = book
        self._stale = True
        if self.get_mapped():
            self._refresh()

    def set_current(self, index):
        self._current = index
        if not self._stale:
            self.chapters.set_current(index)

    def refill_bookmarks(self):
        if self.marks is not None and not self._stale:
            self.marks.refill()
            self._count_marks()

    def _count_marks(self):
        n = len(self.app.db.bookmarks(self.book.id))
        self.tab_marks.set_label(f"Bookmarks {n}" if n else "Bookmarks")

    def _refresh(self):
        if not self._stale or self.book is None:
            return
        self._stale = False
        multi = len(self.book.chapters) > 1
        self.chapters.fill(self.book.chapters if multi else [])
        self.chapters.set_current(self._current)
        self.tab_chapters.set_label(f"Chapters {len(self.book.chapters)}" if multi else "Chapters")
        self.tab_chapters.set_enabled(multi)
        if self.marks is not None:
            self.marks_box.remove(self.marks)
        self.marks = BookmarkList(self.app, self.book, compact=True)
        self.marks_box.append(self.marks)
        self._count_marks()
        if not multi:
            self.tabs.set_active_name("bookmarks")
        elif self.scroller is not None:
            GLib.timeout_add(60, lambda: (self.chapters.reveal_current(self.scroller), False)[1])
