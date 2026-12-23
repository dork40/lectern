"""Book detail page: cover, metadata, progress and a clickable chapter list."""
from gi.repository import Adw, Gio, Gtk

from ..util import format_duration
from .contents import ContentsPanel
from .cover import CoverImage
from .library import time_left_text
from .nowplaying import CoverLight, on_screen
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

        bp_bin = Adw.BreakpointBin(width_request=320, height_request=250)
        scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True)
        self.outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin_top=8, margin_bottom=32,
                             margin_start=24, margin_end=24)
        self.clamp = Adw.Clamp(maximum_size=900, child=self.outer)
        scroller.set_child(self.clamp)
        bp_bin.set_child(scroller)
        toolbar.set_content(bp_bin)
        light = Gtk.Overlay()
        self.background = CoverLight(faint=True)
        light.set_child(self.background)
        light.add_overlay(toolbar)
        self.set_child(light)

        self.top = Gtk.Box()
        self.cover = CoverImage(240, css="large", load_size=320)
        self.background.source = self.cover
        self.top.append(self.cover)

        info = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3, valign=Gtk.Align.CENTER, hexpand=True)
        self.series_label = Gtk.Label(css_classes=["book-series"])
        # selectable for copying, but not focusable, or it opens with the whole title highlighted
        self.title_label = Gtk.Label(css_classes=["book-title"], selectable=True, focusable=False, hexpand=True)
        self.author_label = Gtk.Label(css_classes=["book-author"])
        self.narrator_label = Gtk.Label(css_classes=["quiet"], margin_top=4)
        self.meta_label = Gtk.Label(css_classes=["quiet", "numeric"])
        self.progress = Gtk.ProgressBar(css_classes=["thin"], margin_top=12, margin_bottom=3)
        self.left_label = Gtk.Label(css_classes=["quiet", "numeric"])
        self.labels = (self.series_label, self.title_label, self.author_label, self.narrator_label,
                       self.meta_label, self.left_label)
        for w in (*self.labels[:-1], self.progress, self.left_label):
            info.append(w)
        for label in self.labels:
            label.set_wrap(True)
            label.set_max_width_chars(1)        # the column decides the width, not the text
        self.play_face = Adw.ButtonContent(icon_name="media-playback-start-symbolic", label="Play")
        self.play_button = Gtk.Button(child=self.play_face, css_classes=["suggested-action", "resume"], margin_top=14)
        self.play_button.connect("clicked", self._on_play)
        info.append(self.play_button)
        self.top.append(info)
        self.outer.append(self.top)

        self.contents = ContentsPanel(app, self._on_chapter, scrolls=False)
        self.contents.set_hexpand(True)
        self.outer.append(self.contents)

        self._arrange(240)
        for condition, args in (
                ("min-width: 621sp and max-height: 600sp", (190,)),                  # short: keep Play in view
                ("max-width: 620sp", (220, True)),                                   # narrow: one centred column
                ("min-width: 420sp and max-width: 620sp and max-height: 460sp", (130,)),     # short with large text
                ("min-width: 1040sp and min-height: 601sp", (300, False, True))):    # wide: chapters beside the book
            bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse(condition))
            bp.connect("apply", lambda _b, a=args: self._arrange(*a))
            bp.connect("unapply", lambda _b: self._arrange(240))
            bp_bin.add_breakpoint(bp)

        self._handlers = [
            (app.player, app.player.connect("state-changed", lambda *_: self._sync_playing())),
            (app.player, app.player.connect("chapter-changed", lambda *_: self._sync_playing())),
            (app.player, app.player.connect("position-changed", self._on_position)),
            (app, app.connect("book-updated", self._on_book_updated)),
            (app, app.connect("bookmarks-changed", self._on_bookmarks_changed)),
        ]
        self.connect("hidden", self._on_hidden)
        self.connect("map", self._sync_progress)
        self._fill()

    def _arrange(self, cover, centred=False, wide=False):
        across, down = Gtk.Orientation.HORIZONTAL, Gtk.Orientation.VERTICAL
        self.cover.set_size(cover)
        self.cover.set_halign(Gtk.Align.START if wide else Gtk.Align.CENTER)
        self.outer.set_orientation(across if wide else down)
        self.outer.set_spacing(48 if wide else 26)
        self.clamp.set_maximum_size(1240 if wide else 900)
        self.top.set_orientation(down if centred or wide else across)
        self.top.set_spacing(18 if centred or wide else 30)
        self.top.set_size_request(cover if wide else -1, -1)
        self.top.set_hexpand(not wide)
        self.top.set_valign(Gtk.Align.START if wide else Gtk.Align.FILL)
        self.play_button.set_halign(Gtk.Align.CENTER if centred else Gtk.Align.START)
        for label in self.labels:
            label.set_xalign(0.5 if centred else 0)
            label.set_justify(Gtk.Justification.CENTER if centred else Gtk.Justification.LEFT)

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
        self.background.set_book(b)
        self.title_label.set_label(b.title)
        self.author_label.set_label(b.author or "Unknown author")
        self.narrator_label.set_label(f"Narrated by {b.narrator}" if b.narrator else "")
        self.narrator_label.set_visible(bool(b.narrator))
        series = b.series + (f" · Book {b.series_index}" if b.series_index else "") if b.series else ""
        self.series_label.set_label(series)
        self.series_label.set_visible(bool(series))
        meta = [format_duration(b.duration)]
        if len(b.chapters) > 1:
            meta.append(f"{len(b.chapters)} chapters")
        if b.year:
            meta.append(b.year)
        if b.kind == "folder":
            meta.append(f"{len(b.tracks)} files")
        self.meta_label.set_label(" · ".join(meta))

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
