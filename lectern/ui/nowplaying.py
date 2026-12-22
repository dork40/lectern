"""Full now-playing view (blurred, cover-tinted background) and the mini player bar."""
import colorsys

from gi.repository import Adw, Gdk, GLib, Graphene, Gtk

from ..util import format_duration, format_time
from .bookmarks import BookmarkList
from .contents import ChapterList, ContentsPanel
from .cover import TEXTURES, CoverImage
from .lamp import LAMP, LampCover, lamp_glow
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

BLUR_TEXTURE_SIZE = 96


def _tint(rgb, dark):
    """Derive a background tint from the cover colour that keeps text readable."""
    h, l, s = colorsys.rgb_to_hls(*rgb)
    if dark:
        l, s = min(l, 0.22), min(s, 0.55)
    else:
        l, s = max(l, 0.82), min(s, 0.45)
    return colorsys.hls_to_rgb(h, l, s)


def room_colour(cover_rgb, dark, base=None):
    """The wall behind the player: the theme's background, leaning towards the cover's colour."""
    if base is None:
        base = (0.12, 0.12, 0.14) if dark else (0.94, 0.94, 0.95)
    if cover_rgb is None:
        return base
    tint = _tint(cover_rgb, dark)
    return tuple(b + (t - b) * 0.55 for b, t in zip(base, tint))


class BlurredBackground(Gtk.Widget):
    def __init__(self):
        super().__init__(hexpand=True, vexpand=True, can_target=False)
        self.texture = None
        self.color = None
        self._style = Adw.StyleManager.get_default()
        self._style.connect("notify::dark", lambda *_: self.queue_draw())
        LAMP.connect("changed", lambda *_: self.queue_draw())

    def set_cover(self, path):
        self.texture = None
        self.color = TEXTURES.color(path) if path else None
        if path:
            TEXTURES.load(path, BLUR_TEXTURE_SIZE, lambda tex, p=path: self._loaded(p, tex))
        self.queue_draw()

    def _loaded(self, path, texture):
        self.texture = texture
        self.color = TEXTURES.color(path)
        self.queue_draw()

    def do_snapshot(self, snapshot):
        w, h = self.get_width(), self.get_height()
        if w <= 0 or h <= 0:
            return
        dark = self._style.get_dark()
        rect = Graphene.Rect().init(0, 0, w, h)
        snapshot.push_clip(rect)
        if self.texture is not None:
            tw, th = self.texture.get_width(), self.texture.get_height()
            scale = max(w / tw, h / th) * 1.35
            dw, dh = tw * scale, th * scale
            snapshot.push_blur(min(w, h) * 0.12 + 30)
            snapshot.save()
            snapshot.translate(Graphene.Point().init((w - dw) / 2, (h - dh) / 2))
            self.texture.snapshot(snapshot, dw, dh)
            snapshot.restore()
            snapshot.pop()
        tint = Gdk.RGBA()
        tint.red, tint.green, tint.blue = room_colour(self.color, dark, LAMP.background)
        tint.alpha = 0.86 if self.texture is not None else 1.0
        snapshot.append_color(tint, rect)
        snapshot.pop()


class NowPlayingView(Adw.BreakpointBin):
    def __init__(self, app, window):
        super().__init__(width_request=320, height_request=480)
        self.app = app
        self.window = window
        self._scrubbing = False
        self._seek_source = 0
        self._chapter = None
        p = app.player

        overlay = Gtk.Overlay()
        self.background = BlurredBackground()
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
        toolbar.add_top_bar(header)

        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0, valign=Gtk.Align.CENTER,
                       margin_start=20, margin_end=20, margin_bottom=20)
        self.cover = LampCover(260, load_size=460)
        self.cover.set_margin_bottom(20)
        body.append(self.cover)
        self.title = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["np-title"], lines=2,
                               ellipsize=3)
        self.author = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["np-author"], lines=2,
                                ellipsize=3)
        self.casting_label = Gtk.Label(css_classes=["accent", "np-casting"], margin_top=6, visible=False, ellipsize=3)
        for w in (self.title, self.author, self.casting_label):
            body.append(w)

        # the chapter, with its neighbours one click away on either side
        chapter = Gtk.Box(spacing=8, margin_top=14)
        self.prev_ch = Gtk.Button(icon_name="lectern-chapter-prev-symbolic", tooltip_text="Previous Chapter",
                                  css_classes=["circular", "flat", "np-small"], valign=Gtk.Align.CENTER)
        self.prev_ch.connect("clicked", lambda *_: p.previous_chapter())
        self.next_ch = Gtk.Button(icon_name="lectern-chapter-next-symbolic", tooltip_text="Next Chapter",
                                  css_classes=["circular", "flat", "np-small"], valign=Gtk.Align.CENTER)
        self.next_ch.connect("clicked", lambda *_: p.next_chapter())
        names = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, valign=Gtk.Align.CENTER)
        self.chapter_label = Gtk.Label(justify=Gtk.Justification.CENTER, css_classes=["np-chapter"], ellipsize=3)
        self.chapter_count = Gtk.Label(css_classes=["quiet", "numeric"], ellipsize=3)
        names.append(self.chapter_label)
        names.append(self.chapter_count)
        for w in (self.prev_ch, names, self.next_ch):
            chapter.append(w)
        self.chapter_row = chapter
        body.append(chapter)

        prog = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0, margin_top=6)
        self.scale = Gtk.Scale(orientation=Gtk.Orientation.HORIZONTAL, draw_value=False, css_classes=["np-scale"])
        self.scale.set_adjustment(Gtk.Adjustment(lower=0, upper=1, step_increment=5, page_increment=30))
        self.scale.connect("change-value", self._on_scrub)
        self.scale.update_property([Gtk.AccessibleProperty.LABEL], ["Position in chapter"])
        prog.append(self.scale)
        times = Gtk.CenterBox(margin_start=10, margin_end=10)
        self.elapsed = Gtk.Label(xalign=0, css_classes=["numeric", "quiet"])
        self.book_left = Gtk.Label(css_classes=["numeric", "quiet"], ellipsize=3, margin_start=10, margin_end=10)
        self.remaining = Gtk.Label(xalign=1, css_classes=["numeric", "quiet"])
        times.set_start_widget(self.elapsed)
        times.set_center_widget(self.book_left)
        times.set_end_widget(self.remaining)
        prog.append(times)
        body.append(prog)

        # big hop, small hop, play, small hop, big hop
        controls = Gtk.Box(spacing=8, halign=Gtk.Align.CENTER, margin_top=16)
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
        body.append(controls)

        tools = Adw.WrapBox(child_spacing=0, line_spacing=4, align=0.5, margin_top=18)   # wraps with large text
        tools.append(SpeedButton(app))
        self.audio_button = AudioButton(app)
        tools.append(self.audio_button)
        tools.append(CastButton(app))
        self.chapters_button = Gtk.MenuButton(tooltip_text="Chapters", valign=Gtk.Align.CENTER,
                                              css_classes=["flat", "tool"],
                                              child=ToolFace("Chapters", icon="view-list-symbolic"))
        self.chapters_pop = Gtk.Popover()
        self.chapters_pop.connect("show", lambda *_: self._fill_chapters())
        self.chapters_button.set_popover(self.chapters_pop)
        tools.append(self.chapters_button)
        tools.append(Gtk.Button(child=ToolFace("Mark", icon="lectern-bookmark-add-symbolic"),
                                action_name="app.add-bookmark", tooltip_text="Add Bookmark (Ctrl+D)",
                                valign=Gtk.Align.CENTER, css_classes=["flat", "tool"]))
        self.bookmarks_button = Gtk.MenuButton(tooltip_text="Bookmarks", valign=Gtk.Align.CENTER,
                                               css_classes=["flat", "tool"],
                                               child=ToolFace("Marks", icon="lectern-bookmarks-symbolic"))
        self.bookmarks_pop = Gtk.Popover()
        self.bookmarks_pop.connect("show", lambda *_: self._fill_bookmarks())
        self.bookmarks_button.set_popover(self.bookmarks_pop)
        tools.append(self.bookmarks_button)
        body.append(tools)

        clamp = Adw.Clamp(maximum_size=520, child=body)
        self.clamp = clamp
        scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, child=clamp, hexpand=True,
                                      propagate_natural_height=True)
        # wide windows: what is coming up stays in view beside the player
        self.panel = ContentsPanel(app, self._jump_to_chapter)
        self.panel.set_size_request(380, -1)
        self.panel.add_css_class("np-panel")
        self.panel.set_visible(False)
        columns = Gtk.Box()
        columns.append(scroller)
        columns.append(self.panel)
        toolbar.set_content(columns)
        overlay.add_overlay(toolbar)
        self.set_child(overlay)

        # cover size follows the window: small windows shrink it, maximised/fullscreen ones grow it
        # (heights in sp, so larger text takes room from the cover and not from the controls)
        # Only the last matching breakpoint applies, so every height comes in a narrow and a wide version.
        steps = ((740, 260), (660, 210), (580, 160), (0, 100))
        for wide in (False, True):
            width = "min-width: 860sp" if wide else "max-width: 859sp"
            top = 100000
            for low, size in ((960, 420 if wide else 340), (860, 340)) + steps:
                self._add_layout(f"min-height: {low}sp and max-height: {top - 1}sp and {width}", size, wide)
                top = low
        self._add_layout("max-width: 430sp and min-height: 700sp", 250, False)

        p.connect("book-changed", lambda *_: self._sync_book())
        p.connect("state-changed", lambda *_: self._sync_state())
        p.connect("position-changed", lambda _p, pos: self._sync_position(pos))
        p.connect("chapter-changed", lambda *_: self._sync_chapter())
        p.connect("rate-changed", lambda *_: self._sync_position(p.position))
        p.connect("casting-changed", lambda *_: self._sync_casting())
        app.sleep.connect("tick", lambda *_: self._sync_glow())
        app.sleep.connect("changed", lambda *_: self._sync_glow())
        app.connect("bookmarks-changed", lambda *_: self.panel.refill_bookmarks())
        self.connect("map", lambda *_: self._sync_glow())
        # position ticks 4x/s; skip them while this page is not on screen, catch up on map
        self.connect("map", lambda *_: self._sync_position(p.position))
        self._sync_book()
        self._sync_casting()

    def _add_layout(self, condition, size, wide):
        bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse(condition))
        bp.connect("apply", lambda *_: self._set_layout(size, wide))
        bp.connect("unapply", lambda *_: self._set_layout(260, False))
        self.add_breakpoint(bp)

    def _set_layout(self, size, wide):
        self.cover.set_size(size)
        self.panel.set_visible(wide)
        self.chapters_button.set_visible(not wide and self._multi())
        self.bookmarks_button.set_visible(not wide)

    def _multi(self):
        book = self.app.player.book
        return book is not None and len(book.chapters) > 1

    def do_size_allocate(self, width, height, baseline):
        compact = width < 480
        if self.timer.extend.get_visible() == compact:      # the running timer must fit beside the window buttons
            GLib.idle_add(self._set_compact, compact)
        Adw.BreakpointBin.do_size_allocate(self, width, height, baseline)

    def _set_compact(self, compact):
        self.timer.extend.set_visible(not compact)
        if self.dark_button is not None:
            self.dark_button.set_visible(not compact)
        return False

    def _sync_glow(self):
        if on_screen(self):
            sleep = self.app.sleep
            self.cover.set_glow(lamp_glow(self.app.player.playing, sleep.remaining() if sleep.active else None))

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
        self.background.set_cover(book.cover_path)
        self.title.set_label(book.title)
        self.author.set_label(book.author or "")
        multi = len(book.chapters) > 1
        self.chapter_row.set_visible(multi)
        self.chapters_button.set_visible(multi and not self.panel.get_visible())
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
        self._sync_glow()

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
        text = f"{format_duration(left)} left, {pct}%"
        if abs(p.rate - 1.0) > 0.01:
            text = f"{format_duration(left)} left, {format_duration(left / p.rate)} at {p.rate:g}×"
        self.book_left.set_label(text)
        self.book_left.set_tooltip_text(f"{pct}% of the book")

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
        self.bookmarks_pop.set_child(self._list_scroller(lb))

    @staticmethod
    def _list_scroller(child):
        # the rows ellipsize, so the popover needs a width of its own or it collapses to a sliver
        return Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True,
                                  max_content_height=420, width_request=340, child=child)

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
        scroller = self._list_scroller(lb)
        self.chapters_pop.set_child(scroller)

        def settle():
            lb.reveal_current(scroller)
            if 0 <= p.chapter_index < len(lb.rows):
                lb.rows[p.chapter_index].grab_focus()
            return False
        GLib.timeout_add(80, settle)


class MiniPlayer(Gtk.Box):
    """Bottom bar: thumbnail, title/chapter, skip and play controls, time left, thin progress."""

    def __init__(self, app):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, css_classes=["miniplayer"])
        self.app = app
        p = app.player
        self.progress = Gtk.ProgressBar(css_classes=["thin", "mini-progress"])
        self.append(self.progress)
        row = Gtk.CenterBox(margin_start=12, margin_end=12, margin_top=8, margin_bottom=8,
                            shrink_center_last=True)
        start = Gtk.Box(spacing=12, margin_end=12)
        self.cover = CoverImage(48, css="small")
        self.cover.set_valign(Gtk.Align.CENTER)
        start.append(self.cover)
        text = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER, hexpand=True)
        self.title = Gtk.Label(xalign=0, ellipsize=3, css_classes=["row-title"])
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
        controls = Gtk.Box(spacing=6)
        for b in (self.back, self.play, self.fwd):
            controls.append(b)
        self.row, self.controls = row, controls
        self.left = Gtk.Label(xalign=1, css_classes=["quiet", "numeric"], ellipsize=3, margin_end=8)
        self.set_wide(True)
        self.append(row)
        p.connect("book-changed", lambda *_: self._sync())
        p.connect("chapter-changed", lambda *_: self._sync())
        p.connect("state-changed", lambda *_: self._sync_state())
        p.connect("position-changed", lambda _p, pos: (self._sync_pos(pos), self._sync_left(pos)))
        p.connect("casting-changed", lambda *_: self._sync())
        self.connect("map", lambda *_: (self._sync_pos(p.position, force=True), self._sync_left(p.position)))
        self._sync()

    def set_wide(self, wide):
        """Transport in the middle with the time left at the end; narrow windows drop the time."""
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
            sub = f"On {p.cast_name}: {sub}"
        self.subtitle.set_label(sub)
        self._sync_state()
        self._sync_pos(p.position, force=True)

    def _sync_state(self):
        self.play.set_icon_name("media-playback-pause-symbolic" if self.app.player.playing
                                else "media-playback-start-symbolic")

    def _sync_pos(self, pos, force=False):
        if not force and not on_screen(self):
            return   # hidden (Now Playing open / window unmapped); resynced on map
        d = self.app.player.duration
        self.progress.set_fraction(pos / d if d else 0)
