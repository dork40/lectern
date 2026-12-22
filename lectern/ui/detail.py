"""Book detail page: cover, metadata, progress and a clickable chapter list."""
from gi.repository import Adw, Gio, Gtk

from ..util import format_duration
from .contents import ContentsPanel
from .lamp import LampCover, lamp_glow
from .library import time_left_text
from .nowplaying import on_screen
from .widgets import TimerIndicator


class BookDetailPage(Adw.NavigationPage):
    def __init__(self, app, window, book):
        super().__init__(title=book.title, tag=f"book-{book.id}")
        self.app = app
        self.window = window
        self.book = book

        toolbar = Adw.ToolbarView()
        header = Adw.HeaderBar()
        header.set_title_widget(Gtk.Label(label="", css_classes=["title"]))
        menu = Gio.Menu()
        sect = Gio.Menu()
        sect.append("Edit Details…", f"win.edit-book({book.id})")
        sect.append("Find Cover Online…", f"win.find-cover({book.id})")
        sect.append("Set Cover From File…", f"win.cover-from-file({book.id})")
        sect.append("Embed Cover Into Files…", f"win.embed-cover({book.id})")
        menu.append_section(None, sect)
        sect = Gio.Menu()
        sect.append("Mark as Unfinished" if book.finished else "Mark as Finished", f"win.toggle-finished({book.id})")
        sect.append("Reset Progress", f"win.reset-progress({book.id})")
        sect.append("Open Containing Folder", f"win.open-folder({book.id})")
        menu.append_section(None, sect)
        header.pack_end(Gtk.MenuButton(icon_name="view-more-symbolic", menu_model=menu, tooltip_text="Book Menu"))
        header.pack_end(TimerIndicator(app))
        toolbar.add_top_bar(header)

        # The book on the left, what is in it on the right; one column when narrow.
        bp_bin = Adw.BreakpointBin(width_request=320, height_request=300)
        self.scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True)
        columns = Gtk.Box(spacing=40, margin_top=4, margin_bottom=36, margin_start=32, margin_end=32)
        self.scroller.set_child(Adw.Clamp(maximum_size=1180, child=columns))
        bp_bin.set_child(self.scroller)
        toolbar.set_content(bp_bin)
        self.set_child(toolbar)

        side = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, valign=Gtk.Align.START, width_request=300)
        self.cover = LampCover(264, load_size=460)
        self.cover.set_margin_bottom(16)
        side.append(self.cover)
        # selectable for copying, but not focusable, or it opens with the whole title highlighted
        self.title_label = Gtk.Label(xalign=0, wrap=True, css_classes=["book-title"], selectable=True,
                                     focusable=False, max_width_chars=1, hexpand=True)
        self.author_label = Gtk.Label(xalign=0, wrap=True, css_classes=["book-author"], max_width_chars=1)
        self.series_label = Gtk.Label(xalign=0, wrap=True, css_classes=["accent", "row-title"], max_width_chars=1,
                                      margin_top=4)
        self.narrator_label = Gtk.Label(xalign=0, wrap=True, css_classes=["quiet"], max_width_chars=1, margin_top=4)
        self.meta_label = Gtk.Label(xalign=0, wrap=True, css_classes=["quiet", "numeric"], max_width_chars=1)
        for w in (self.title_label, self.author_label, self.series_label, self.narrator_label, self.meta_label):
            side.append(w)
        self.progress = Gtk.ProgressBar(css_classes=["thin"], margin_top=14)
        side.append(self.progress)
        self.left_label = Gtk.Label(xalign=0, css_classes=["quiet", "numeric"], margin_top=4)
        side.append(self.left_label)
        self.play_face = Adw.ButtonContent(icon_name="media-playback-start-symbolic", label="Play")
        self.play_button = Gtk.Button(child=self.play_face, css_classes=["suggested-action", "resume"],
                                      margin_top=14)
        self.play_button.connect("clicked", self._on_play)
        side.append(self.play_button)
        columns.append(side)

        self.contents = ContentsPanel(app, self._on_chapter, scrolls=False)
        self.contents.set_hexpand(True)
        self.contents.set_margin_top(20)
        columns.append(self.contents)

        bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse("max-width: 720sp"))
        bp.add_setter(columns, "orientation", Gtk.Orientation.VERTICAL)
        bp.add_setter(columns, "spacing", 12)
        bp.add_setter(columns, "margin-start", 16)
        bp.add_setter(columns, "margin-end", 16)
        for lbl in (self.series_label, self.title_label, self.author_label, self.narrator_label,
                    self.meta_label, self.left_label):
            bp.add_setter(lbl, "xalign", 0.5)
            bp.add_setter(lbl, "justify", Gtk.Justification.CENTER)
        bp.add_setter(self.play_button, "halign", Gtk.Align.CENTER)
        bp.connect("apply", lambda *_: self.cover.set_size(210))
        bp.connect("unapply", lambda *_: self.cover.set_size(264))
        bp_bin.add_breakpoint(bp)
        # short windows: keep the play button in view
        short = Adw.Breakpoint.new(Adw.BreakpointCondition.parse("min-width: 720.1sp and max-height: 600sp"))
        short.connect("apply", lambda *_: self.cover.set_size(150))
        short.connect("unapply", lambda *_: self.cover.set_size(264))
        bp_bin.add_breakpoint(short)

        self._handlers = [
            (app.player, app.player.connect("state-changed", lambda *_: self._sync_playing())),
            (app.player, app.player.connect("chapter-changed", lambda *_: self._sync_playing())),
            (app.player, app.player.connect("position-changed", self._on_position)),
            (app, app.connect("book-updated", self._on_book_updated)),
            (app, app.connect("bookmarks-changed", self._on_bookmarks_changed)),
        ]
        self.connect("hidden", self._on_hidden)
        self.connect("map", self._sync_progress)
        self.connect("map", lambda *_: self._sync_glow())
        self._fill()

    def _on_hidden(self, *_):
        # Pages are rebuilt each time they are opened; drop signal handlers once gone.
        if self.window.nav.find_page(self.get_tag()) is None:
            for obj, hid in self._handlers:
                obj.disconnect(hid)
            self._handlers = []

    def _on_bookmarks_changed(self, _app, book_id):
        if book_id == self.book.id:
            self.contents.refill_bookmarks()

    def _on_book_updated(self, _app, book_id):
        if book_id == self.book.id:
            fresh = self.app.db.get_book(book_id)
            if fresh:
                self.book = fresh
                self._fill()

    def _fill(self):
        b = self.book
        self.set_title(b.title)
        self.cover.set_book(b)
        self.title_label.set_label(b.title)
        self.author_label.set_label(b.author or "Unknown author")
        self.narrator_label.set_label(f"Read by {b.narrator}" if b.narrator else "")
        self.narrator_label.set_visible(bool(b.narrator))
        series = b.series + (f", book {b.series_index}" if b.series_index else "") if b.series else ""
        self.series_label.set_label(series)
        self.series_label.set_visible(bool(series))
        meta = [format_duration(b.duration)]
        if len(b.chapters) > 1:
            meta.append(f"{len(b.chapters)} chapters")
        if b.year:
            meta.append(b.year)
        if b.kind == "folder":
            meta.append(f"{len(b.tracks)} files")
        self.meta_label.set_label(", ".join(meta))

        self.contents.set_book(b)
        self._sync_playing()

    def _is_current(self):
        p = self.app.player
        return p.book is not None and p.book.id == self.book.id

    def _sync_playing(self):
        p = self.app.player
        current = self._is_current()
        pos = p.position if current else self.book.position
        if current:
            self.book.position = pos
        if current and p.playing:
            label = "Pause"
        elif self.book.finished:
            label = "Listen Again"
        elif self.book.position > 1:
            label = "Resume"
        else:
            label = "Play"
        self.play_face.set_label(label)
        self.play_face.set_icon_name("media-playback-pause-symbolic" if label == "Pause"
                                     else "media-playback-start-symbolic")
        self.progress.set_fraction(self.book.progress)
        self.progress.set_visible(self.book.position > 1 or self.book.finished)
        self.left_label.set_label(time_left_text(self.book))
        idx = self.book.chapter_index(pos) if (current or self.book.position > 1) else -1
        self.contents.set_current(len(self.book.chapters) if self.book.finished and not current else idx)
        self._sync_glow()

    def _sync_glow(self):
        sleep = self.app.sleep
        self.cover.set_glow(lamp_glow(self._is_current() and self.app.player.playing,
                                      sleep.remaining() if sleep.active else None))

    def _on_position(self, _player, pos):
        if self._is_current():
            self.book.position = pos
            if on_screen(self):   # hidden / minimized: skip redraws, resynced on map
                self._sync_progress()

    def _sync_progress(self, *_a):
        self.progress.set_fraction(self.book.progress)
        self.left_label.set_label(time_left_text(self.book))

    def _on_play(self, _btn):
        if self._is_current():
            self.app.player.toggle()
        else:
            self.app.play_book(self.book)

    def _on_chapter(self, chapter):
        if self._is_current():
            self.app.jump_to(chapter.start, chapter.title)
            self.app.player.play()
        else:
            self.app.play_book(self.book, position=chapter.start)
