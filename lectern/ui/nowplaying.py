"""Full now-playing view (blurred, cover-tinted background) and the mini player bar."""
from gi.repository import Adw, Gdk, GLib, Graphene, Gsk, Gtk

from ..util import format_duration, format_time
from .art import mix
from .bookmarks import BookmarkList
from .contents import ChapterList, ContentsPanel
from .cover import LIGHT, TEXTURES, CoverImage, book_color, color_stop, rgba, tint
from .widgets import AudioButton, CastButton, SkipButton, SpeedButton, TimerIndicator, ToolFace


_HIDDEN_STATES = 0
for _n in ("SUSPENDED", "MINIMIZED"):
    _HIDDEN_STATES |= int(getattr(Gdk.ToplevelState, _n, 0))


def on_screen(widget):
    """Mapped and not in a minimized/suspended toplevel (Wayland keeps those mapped)."""
    if not widget.get_mapped():
        return False
    root = getattr(widget, "get_root", lambda: None)()
    surface = root.get_surface() if root is not None and hasattr(root, "get_surface") else None
    if surface is None or not hasattr(surface, "get_state"):
        return True
    return not (int(surface.get_state()) & _HIDDEN_STATES)


class CoverLight(Gtk.Widget):
    """The room behind the player, lit by the cover: bright around it, falling off to the edges."""

    # how much of the light the veil holds back at the cover, on the way out and in the corners
    VEIL = {True: (0.46, 0.76, 0.90), False: (0.62, 0.82, 0.92)}

    def __init__(self, faint=False):
        super().__init__(hexpand=True, vexpand=True, can_target=False)
        self.faint = faint           # only a glow on the theme's plain background
        self.source = None           # the widget the light comes from
        self.texture = None
        self.color = None
        self._path = None
        self._style = Adw.StyleManager.get_default()
        self._style.connect("notify::dark", lambda *_: self.queue_draw())

    def set_book(self, book):
        self._path = path = book.cover_path
        self.texture = None
        self.color = book_color(path, book.title, book.author)
        if path:
            TEXTURES.load(path, LIGHT, lambda tex, p=path: self._loaded(p, tex))
        self.queue_draw()

    def _loaded(self, path, texture):
        if path == self._path:
            self.texture = texture
            self.color = TEXTURES.color(path)
            self.queue_draw()

    def _wall(self, dark):
        """The theme's own background, leaning towards the cover."""
        ok, bg = self.get_style_context().lookup_color("window_bg_color")
        base = (bg.red, bg.green, bg.blue) if ok else ((0.12,) * 3 if dark else (0.95,) * 3)
        if self.faint:
            return base
        return mix(base, tint(self.color, dark), 0.62 if dark else 0.7) if self.color else base

    def do_snapshot(self, snapshot):
        w, h = self.get_width(), self.get_height()
        if w <= 0 or h <= 0:
            return
        dark = self._style.get_dark()
        rect = Graphene.Rect().init(0, 0, w, h)
        wall = self._wall(dark)
        snapshot.append_color(rgba(wall), rect)
        x, y = w / 2, h * 0.36
        if self.source is not None:
            ok, bounds = self.source.compute_bounds(self)
            if ok and bounds.get_width() > 0:
                x, y = bounds.get_x() + bounds.get_width() / 2, bounds.get_y() + bounds.get_height() / 2
        if self.texture is not None:
            side = 2 * max(x, w - x, y, h - y)          # reaches every corner, with the cover in the middle
            snapshot.push_clip(rect)
            snapshot.append_scaled_texture(self.texture, Gsk.ScalingFilter.LINEAR,
                                           Graphene.Rect().init(x - side / 2, y - side / 2, side, side))
            snapshot.pop()
        elif self.color:
            snapshot.append_color(rgba(self.color, 0.6), rect)
        near, mid, far = (0.70, 0.90, 1.0) if self.faint else self.VEIL[dark]
        reach = max(w, h) * 0.78
        snapshot.append_radial_gradient(rect, Graphene.Point().init(x, y), reach, reach, 0, 1,
                                        [color_stop(0, rgba(wall, near)), color_stop(0.42, rgba(wall, mid)),
                                         color_stop(1, rgba(wall, far))])


# How the player is laid out: (condition, arrangement, cover size). Of all that match, the last one applies.
# Heights are in sp, so larger text takes its room from the cover and not from the controls.
STACKED, SIDE, PANEL = "stacked", "side", "panel"      # cover on top / cover left / on top, with chapters beside


def player_layouts():
    out = []

    def steps(sizes, limit, arrangement, cap=10000, top=None):
        for low, size in sizes:
            cond = [f"min-height: {low}sp"] if low else []
            if top:
                cond.append(f"max-height: {top - 1}sp")
            out.append((" and ".join(cond + limit), arrangement, min(size, cap)))
            top = low
    tall = ((940, 440), (860, 380), (800, 330), (740, 290), (680, 230), (620, 180), (560, 130), (0, 84))
    steps(tall, ["min-width: 440sp"], STACKED)
    steps(tall, ["max-width: 439sp"], STACKED, cap=264)
    steps(((560, 300), (500, 270), (430, 240), (380, 190), (0, 130)), ["min-width: 680sp"], SIDE, top=640)
    steps(((500, 200), (430, 170), (0, 110)), ["min-width: 440sp and max-width: 679sp"], SIDE, top=640)
    steps(((970, 480), (870, 420), (820, 370), (760, 320), (700, 270), (640, 210)), ["min-width: 1040sp"], PANEL)
    return out


class NowPlayingView(Adw.BreakpointBin):
    def __init__(self, app, window):
        super().__init__(width_request=320, height_request=300)
        self.app = app
        self.window = window
        self._scrubbing = False
        self._seek_source = 0
        self._chapter = None
        self.arrangement = None
        p = app.player

        overlay = Gtk.Overlay()
        self.background = CoverLight()
        overlay.set_child(self.background)

        toolbar = Adw.ToolbarView(top_bar_style=Adw.ToolbarStyle.FLAT, css_classes=["nowplaying"])
        header = Adw.HeaderBar(show_title=False)
        close = Gtk.Button(icon_name="go-down-symbolic", tooltip_text="Back to Library")
        close.connect("clicked", lambda *_: window.close_now_playing())
        header.pack_start(close)
        details = Gtk.Button(icon_name="lectern-details-symbolic", tooltip_text="Book Details & Chapters")
        details.connect("clicked", lambda *_: self._open_details())
        header.pack_end(details)
        self.dark_button = None
        if app.screen.available:
            self.dark_button = Gtk.Button(icon_name="lectern-screen-off-symbolic", action_name="app.screen-off",
                                          tooltip_text="Turn Off Screen and Keyboard Light (Ctrl+B)")
            header.pack_end(self.dark_button)
        self.timer = TimerIndicator(app)
        header.pack_end(self.timer)
        header.pack_end(CastButton(app))
        toolbar.add_top_bar(header)

        self.body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER,
                            margin_start=24, margin_end=24, margin_bottom=20)
        self.cover = CoverImage(290, css="large", load_size=460)
        self.background.source = self.cover
        self.body.append(self.cover)
        column = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER, hexpand=True)
        self.body.append(column)

        self.title = Gtk.Label(wrap=True, css_classes=["np-title"], lines=2, ellipsize=3)
        self.author = Gtk.Label(wrap=True, css_classes=["np-author"], lines=1, ellipsize=3)
        self.casting_label = Gtk.Label(css_classes=["accent", "caption-heading"], margin_top=6, visible=False,
                                       ellipsize=3)
        for w in (self.title, self.author, self.casting_label):
            column.append(w)

        # the chapter, with its neighbours one click away
        self.chapter_row = Gtk.Box(spacing=4, margin_top=14)
        self.prev_ch = Gtk.Button(icon_name="lectern-chapter-prev-symbolic", tooltip_text="Previous Chapter",
                                  css_classes=["circular", "flat", "np-small"], valign=Gtk.Align.CENTER)
        self.prev_ch.connect("clicked", lambda *_: p.previous_chapter())
        self.next_ch = Gtk.Button(icon_name="lectern-chapter-next-symbolic", tooltip_text="Next Chapter",
                                  css_classes=["circular", "flat", "np-small"], valign=Gtk.Align.CENTER)
        self.next_ch.connect("clicked", lambda *_: p.next_chapter())
        self.chapter_names = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, valign=Gtk.Align.CENTER)
        self.chapter_label = Gtk.Label(css_classes=["np-chapter"], ellipsize=3)
        self.chapter_count = Gtk.Label(css_classes=["quiet", "numeric"], ellipsize=3)
        self.chapter_names.append(self.chapter_label)
        self.chapter_names.append(self.chapter_count)
        for w in (self.prev_ch, self.chapter_names, self.next_ch):
            self.chapter_row.append(w)
        column.append(self.chapter_row)

        prog = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin_top=6)
        self.scale = Gtk.Scale(orientation=Gtk.Orientation.HORIZONTAL, draw_value=False, css_classes=["np-scale"])
        self.scale.set_adjustment(Gtk.Adjustment(lower=0, upper=1, step_increment=5, page_increment=30))
        self.scale.connect("change-value", self._on_scrub)
        self.scale.update_property([Gtk.AccessibleProperty.LABEL], ["Position in chapter"])
        prog.append(self.scale)
        times = Gtk.CenterBox(margin_start=2, margin_end=2)
        self.elapsed = Gtk.Label(xalign=0, css_classes=["numeric", "np-time"])
        self.book_left = Gtk.Label(css_classes=["numeric", "quiet"], ellipsize=3, margin_start=10, margin_end=10)
        self.remaining = Gtk.Label(xalign=1, css_classes=["numeric", "np-time"])
        times.set_start_widget(self.elapsed)
        times.set_center_widget(self.book_left)
        times.set_end_widget(self.remaining)
        prog.append(times)
        column.append(prog)

        # big hop, small hop, play, small hop, big hop
        self.controls = controls = Gtk.Box(spacing=8, halign=Gtk.Align.CENTER, margin_top=14)
        self.back = SkipButton(app, forward=False, css_classes=["np-skip"])
        self.fine_back = SkipButton(app, forward=False, css_classes=["np-fine"], fine=True)
        self.play = Gtk.Button(icon_name="media-playback-start-symbolic", css_classes=["circular", "np-play"],
                               tooltip_text="Play/Pause (Space)", valign=Gtk.Align.CENTER, margin_start=6,
                               margin_end=6)
        self.play.connect("clicked", lambda *_: app.toggle())
        self.fine_fwd = SkipButton(app, forward=True, css_classes=["np-fine"], fine=True)
        self.fwd = SkipButton(app, forward=True, css_classes=["np-skip"])
        for b in (self.back, self.fine_back, self.play, self.fine_fwd, self.fwd):
            controls.append(b)
        column.append(controls)

        self.tools = tools = Adw.WrapBox(child_spacing=2, line_spacing=4, align=0.5, margin_top=14)   # wraps with large text
        tools.append(SpeedButton(app))
        self.audio_button = AudioButton(app)
        tools.append(self.audio_button)
        self.chapters_button = Gtk.MenuButton(tooltip_text="Chapters", valign=Gtk.Align.CENTER,
                                              css_classes=["flat", "tool"],
                                              child=ToolFace("Chapters", icon="view-list-symbolic"))
        self.chapters_pop = Gtk.Popover()
        self.chapters_pop.connect("show", lambda *_: self._fill_chapters())
        self.chapters_button.set_popover(self.chapters_pop)
        tools.append(self.chapters_button)
        tools.append(Gtk.Button(child=ToolFace("Add mark", icon="lectern-bookmark-add-symbolic"),
                                action_name="app.add-bookmark", tooltip_text="Add Bookmark (Ctrl+D)",
                                valign=Gtk.Align.CENTER, css_classes=["flat", "tool"]))
        self.bookmarks_button = Gtk.MenuButton(tooltip_text="Bookmarks", valign=Gtk.Align.CENTER,
                                               css_classes=["flat", "tool"],
                                               child=ToolFace("Bookmarks", icon="lectern-bookmarks-symbolic"))
        self.bookmarks_pop = Gtk.Popover()
        self.bookmarks_pop.connect("show", lambda *_: self._fill_bookmarks())
        self.bookmarks_button.set_popover(self.bookmarks_pop)
        tools.append(self.bookmarks_button)
        column.append(tools)

        self.clamp = Adw.Clamp(maximum_size=520, child=self.body)
        scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, child=self.clamp, hexpand=True,
                                      propagate_natural_height=True)
        # wide windows: what is coming up stays in view beside the player
        self.panel = ContentsPanel(app, self._jump_to_chapter)
        self.panel.set_size_request(400, -1)
        self.panel.add_css_class("np-panel")
        self.panel.set_visible(False)
        columns = Gtk.Box()
        columns.append(scroller)
        columns.append(self.panel)
        toolbar.set_content(columns)
        overlay.add_overlay(toolbar)
        self.set_child(overlay)

        self._set_layout(STACKED, 290)
        for condition, arrangement, size in player_layouts():
            bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse(condition))
            bp.connect("apply", lambda _b, a=arrangement, s=size: self._set_layout(a, s))
            self.add_breakpoint(bp)
        narrow = "max-width: 439sp"
        self.connect("notify::current-breakpoint", lambda *_: self._set_compact(
            self.get_current_breakpoint() is not None
            and narrow in self.get_current_breakpoint().get_condition().to_string()))

        p.connect("book-changed", lambda *_: self._sync_book())
        p.connect("state-changed", lambda *_: self._sync_state())
        p.connect("position-changed", lambda _p, pos: self._sync_position(pos))
        p.connect("chapter-changed", lambda *_: self._sync_chapter())
        p.connect("rate-changed", lambda *_: self._sync_position(p.position))
        p.connect("casting-changed", lambda *_: self._sync_casting())
        app.connect("bookmarks-changed", lambda *_: self.panel.refill_bookmarks())
        # position ticks 4x/s; skip them while this page is not on screen, catch up on map
        self.connect("map", lambda *_: self._sync_position(p.position))
        self._sync_book()
        self._sync_casting()

    def _set_layout(self, arrangement, size):
        self.cover.set_size(size)
        side = arrangement == SIDE
        self.clamp.set_maximum_size(size + 600 if side else max(520, size + 100))
        if arrangement == self.arrangement:
            return
        self.arrangement = arrangement
        self.body.set_orientation(Gtk.Orientation.HORIZONTAL if side else Gtk.Orientation.VERTICAL)
        self.body.set_spacing(32 if side else 20)
        self.cover.set_valign(Gtk.Align.CENTER if side else Gtk.Align.START)
        # beside the cover everything starts at one edge, and the chapter arrows move to the end of the line
        for label in (self.title, self.author, self.casting_label, self.chapter_label, self.chapter_count):
            label.set_xalign(0 if side else 0.5)
            label.set_justify(Gtk.Justification.LEFT if side else Gtk.Justification.CENTER)
        self.chapter_row.reorder_child_after(self.prev_ch, self.chapter_names if side else None)
        panel = arrangement == PANEL
        self.panel.set_visible(panel)
        self.chapters_button.set_visible(not panel and self._multi())
        self.bookmarks_button.set_visible(not panel)

    def _set_compact(self, compact):
        """Phone width: the controls, and a running timer beside the window buttons, have to fit."""
        self.controls.set_spacing(3 if compact else 8)
        self.body.set_margin_start(16 if compact else 24)
        self.body.set_margin_end(16 if compact else 24)
        self.tools.set_child_spacing(0 if compact else 2)
        self.timer.extend.set_visible(not compact)
        self.timer.cancel.set_visible(not compact)
        if self.dark_button is not None:
            self.dark_button.set_visible(not compact)

    def _multi(self):
        book = self.app.player.book
        return book is not None and len(book.chapters) > 1

    def update_skip_labels(self):
        for b in (self.back, self.fwd, self.fine_back, self.fine_fwd, self.window.mini.back, self.window.mini.fwd):
            b.refresh()

    def _open_details(self):
        if self.app.player.book:
            self.window.close_now_playing()
            self.window.show_book(self.app.player.book)

    def _sync_book(self):
        book = self.app.player.book
        if not book:
            return
        self.cover.set_book(book)
        self.background.set_book(book)
        self.title.set_label(book.title)
        self.author.set_label(book.author or "")
        multi = len(book.chapters) > 1
        self.chapter_row.set_visible(multi)
        self.chapters_button.set_visible(multi and self.arrangement != PANEL)
        self.panel.set_book(book)
        self._chapter = None
        self._sync_chapter()
        self._sync_state()

    def _sync_casting(self):
        p = self.app.player
        self.casting_label.set_visible(p.casting)
        if p.casting:
            self.casting_label.set_label(f"Playing on {p.cast_name}")
        effects_ok = p.cast_supports_effects
        self.audio_button.set_sensitive(effects_ok)
        self.audio_button.set_tooltip_text("Audio Boost & Effects" if effects_ok
                                           else "Audio effects aren't available on Chromecast")

    def _sync_state(self):
        playing = self.app.player.playing
        self.play.set_icon_name("media-playback-pause-symbolic" if playing else "media-playback-start-symbolic")

    def _sync_chapter(self):
        p = self.app.player
        if not p.book:
            return
        ch = p.chapter
        self._chapter = ch
        idx = p.chapter_index
        if ch is not None:
            self.chapter_label.set_label(ch.title)
            self.chapter_label.set_tooltip_text(ch.title)
            self.chapter_count.set_label(f"Chapter {idx + 1} of {len(p.book.chapters)}")
        self.panel.set_current(idx)
        self._sync_position(p.position)

    def _bounds(self):
        p = self.app.player
        ch = self._chapter
        if ch is not None and len(p.book.chapters) > 1:
            return ch.start, ch.end
        return 0.0, p.duration

    def _sync_position(self, pos):
        p = self.app.player
        if not p.book or self._scrubbing or not on_screen(self):
            return
        start, end = self._bounds()
        adj = self.scale.get_adjustment()
        adj.configure(min(max(pos, start), end), start, end, 5, 30, 0)
        self._set_time_labels(pos, start, end)

    def _set_time_labels(self, pos, start, end):
        p = self.app.player
        self.elapsed.set_label(format_time(pos - start, force_hours=end - start >= 3600))
        self.remaining.set_label("-" + format_time(end - pos, force_hours=end - start >= 3600))
        left = max(0.0, p.duration - pos)
        pct = int(100 * pos / p.duration) if p.duration else 0
        text = f"{pct}% · {format_duration(left)} left"
        if abs(p.rate - 1.0) > 0.01:
            text = f"{pct}% · {format_duration(left / p.rate)} left at {p.rate:g}×"
        if text != self.book_left.get_label():
            self.book_left.set_label(text)
            self.book_left.set_tooltip_text(f"{format_duration(left)} left in the book")

    def _on_scrub(self, scale, _scroll, value):
        start, end = self._bounds()
        value = min(max(value, start), end)
        self._scrubbing = True
        self._set_time_labels(value, start, end)
        if self._seek_source:
            GLib.source_remove(self._seek_source)
        self._seek_source = GLib.timeout_add(120, self._commit_scrub, value)
        return False

    def _commit_scrub(self, value):
        self._seek_source = 0
        self._scrubbing = False
        self.app.jump_to(value, "the new position")
        return False

    def _fill_bookmarks(self):
        book = self.app.player.book
        if not book:
            return
        lb = BookmarkList(self.app, book, on_jump=self.bookmarks_pop.popdown, compact=True)
        self.bookmarks_pop.set_child(self._list_scroller("Bookmarks", lb))

    @staticmethod
    def _list_scroller(title, child):
        # the rows ellipsize, so the popover needs a width of its own or it collapses to a sliver
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, width_request=340)
        box.append(Gtk.Label(label=title, xalign=0, css_classes=["heading", "panel-title"]))
        box.scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True,
                                          max_content_height=400, child=child)
        box.append(box.scroller)
        return box

    def _jump_to_chapter(self, chapter):
        self.app.jump_to(chapter.start, chapter.title)
        self.chapters_pop.popdown()

    def _fill_chapters(self):
        p = self.app.player
        if not p.book:
            return
        lb = ChapterList(self._jump_to_chapter)
        lb.fill(p.book.chapters)
        lb.set_current(p.chapter_index)
        box = self._list_scroller("Chapters", lb)
        self.chapters_pop.set_child(box)

        def settle():
            lb.reveal_current(box.scroller)
            if 0 <= p.chapter_index < len(lb.rows):
                lb.rows[p.chapter_index].grab_focus()
            return False
        GLib.timeout_add(80, settle)


class MiniPlayer(Gtk.Box):
    """Bottom bar: cover, title/chapter, skip and play controls, time left, thin progress."""

    def __init__(self, app):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, css_classes=["miniplayer"])
        self.app = app
        p = app.player
        self.set_overflow(Gtk.Overflow.HIDDEN)          # the progress line follows the rounded corners
        row = Gtk.CenterBox(margin_start=8, margin_end=10, margin_top=8, margin_bottom=7, shrink_center_last=True)
        start = Gtk.Box(spacing=12, margin_end=12)
        self.cover = CoverImage(46, css="small")
        self.cover.set_valign(Gtk.Align.CENTER)
        start.append(self.cover)
        text = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER, hexpand=True, spacing=1)
        self.title = Gtk.Label(xalign=0, ellipsize=3, css_classes=["heading"])
        self.subtitle = Gtk.Label(xalign=0, ellipsize=3, css_classes=["quiet"])
        text.append(self.title)
        text.append(self.subtitle)
        start.append(text)
        row.set_start_widget(start)
        self.back = SkipButton(app, forward=False)
        self.play = Gtk.Button(icon_name="media-playback-start-symbolic", css_classes=["circular", "mini-play"],
                               valign=Gtk.Align.CENTER, tooltip_text="Play/Pause")
        self.play.connect("clicked", lambda *_: app.toggle())
        self.fwd = SkipButton(app, forward=True)
        self.controls = Gtk.Box(spacing=6)
        for b in (self.back, self.play, self.fwd):
            self.controls.append(b)
        self.row = row
        self.left = Gtk.Label(xalign=1, css_classes=["quiet", "numeric"], ellipsize=3, margin_end=8, margin_start=12)
        self.set_wide(True)
        self.append(row)
        self.progress = Gtk.ProgressBar(css_classes=["thin", "mini-progress"])
        self.append(self.progress)
        p.connect("book-changed", lambda *_: self._sync())
        p.connect("chapter-changed", lambda *_: self._sync())
        p.connect("state-changed", lambda *_: self._sync_state())
        p.connect("position-changed", lambda _p, pos: (self._sync_pos(pos), self._sync_left(pos)))
        p.connect("casting-changed", lambda *_: self._sync())
        self.connect("map", lambda *_: (self._sync_pos(p.position, force=True), self._sync_left(p.position)))
        self._sync()

    def set_wide(self, wide):
        """Controls in the middle and the time left at the end; narrow windows drop the time."""
        self.row.set_center_widget(None)
        self.row.set_end_widget(None)
        if wide:
            self.row.set_center_widget(self.controls)
            self.row.set_end_widget(self.left)
        else:
            self.row.set_end_widget(self.controls)

    def _sync_left(self, pos):
        p = self.app.player
        if p.book and self.left.get_mapped():
            text = f"{format_duration(max(0.0, p.duration - pos))} left"
            if text != self.left.get_label():       # changes once a minute; ticks come four times a second
                self.left.set_label(text)

    def _sync(self):
        p = self.app.player
        if not p.book:
            return
        self.cover.set_book(p.book)
        self.title.set_label(p.book.title)
        ch = p.chapter
        sub = ch.title if ch is not None and len(p.book.chapters) > 1 else (p.book.author or "")
        if p.casting:
            sub = f"On {p.cast_name} · {sub}"
        self.subtitle.set_label(sub)
        self._sync_state()
        self._sync_pos(p.position, force=True)
        self._sync_left(p.position)

    def _sync_state(self):
        self.play.set_icon_name("media-playback-pause-symbolic" if self.app.player.playing
                                else "media-playback-start-symbolic")

    def _sync_pos(self, pos, force=False):
        if not force and not on_screen(self):
            return   # hidden (Now Playing open / window unmapped); resynced on map
        d = self.app.player.duration
        self.progress.set_fraction(pos / d if d else 0)
