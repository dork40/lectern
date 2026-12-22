"""Sleep timer, cover picker, metadata editor and preferences dialogs."""
import datetime as dt
import logging
from pathlib import Path

from gi.repository import Adw, Gdk, Gio, GLib, GObject, Gtk, PangoCairo

from .. import covers, stats, themes
from ..sleeptimer import PRESETS
from ..util import format_clock, format_duration, run_in_thread
from . import art
from .cover import CoverImage, TEXTURES
from .lamp import LAMP, EmptyState

log = logging.getLogger(__name__)


# --------------------------------------------------------------------------- #
# Sleep timer
# --------------------------------------------------------------------------- #

def _two_lines(first, second):
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
    box.append(Gtk.Label(label=first, css_classes=["minutes", "numeric"]))
    box.append(Gtk.Label(label=second, css_classes=["until", "numeric"]))
    return box


def lights_out(seconds, now=None):
    """The clock time ``seconds`` from now, as shown on the presets."""
    return format_clock((now or dt.datetime.now()) + dt.timedelta(seconds=seconds))


class SleepTimerDialog(Adw.Dialog):
    def __init__(self, app):
        super().__init__(title="Sleep Timer", content_width=440)
        self.app = app
        last = app.setting("sleep_last") or {}
        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        if app.sleep.active:
            left = app.sleep.remaining() or 0
            running = Adw.PreferencesGroup()
            row = Adw.ActionRow(title=f"Lights out at {lights_out(left)}",
                                subtitle="At the end of this chapter" if app.sleep.mode == "chapter"
                                else f"{format_duration(left)} to go")
            row.add_prefix(Gtk.Image(icon_name="lectern-sleep-symbolic", css_classes=["accent"]))
            running.add(row)
            cancel = Adw.ButtonRow(title="Cancel Running Timer")
            cancel.add_css_class("destructive-action")      # css_classes= would drop the row's own class
            cancel.connect("activated", lambda *_: (app.sleep.cancel(), self.close()))
            running.add(cancel)
            page.add(running)

        presets = Adw.PreferencesGroup(title="Stop playing in")
        flow = Gtk.FlowBox(selection_mode=Gtk.SelectionMode.NONE, homogeneous=True, max_children_per_line=3,
                           min_children_per_line=3, column_spacing=8, row_spacing=8)
        for m in PRESETS:
            b = Gtk.Button(child=_two_lines(f"{m} min", lights_out(m * 60)), css_classes=["timer-preset"])
            if last.get("mode") == "duration" and last.get("minutes") == m:
                b.add_css_class("suggested-action")
            b.connect("clicked", lambda _b, m=m: self._start(minutes=m))
            flow.append(b)
        presets.add(flow)
        p = app.player
        has_chapters = p.book is not None and len(p.book.chapters) > 0
        note = "Needs a book with chapters"
        if has_chapters and p.chapter is not None:
            left = max(0, p.chapter.end - p.position) / (p.rate or 1)
            note = f"{format_duration(left)}, {lights_out(left)}"
        chapter = Gtk.Button(child=_two_lines("End of this chapter", note), css_classes=["timer-preset"], margin_top=8)
        if last.get("mode") == "chapter":
            chapter.add_css_class("suggested-action")
        chapter.set_sensitive(has_chapters)
        chapter.connect("clicked", lambda *_: self._start(chapter=True))
        presets.add(chapter)
        page.add(presets)

        custom = Adw.PreferencesGroup()
        total = 30 * 60
        if last.get("mode") == "duration":
            total = int(last.get("seconds", int(last.get("minutes", 30)) * 60))
        box = Adw.ExpanderRow(title="Another length", expanded=last.get("mode") == "duration"
                              and last.get("minutes") not in PRESETS)
        self.hours = Adw.SpinRow.new_with_range(0, 12, 1)
        self.hours.set_title("Hours")
        self.hours.set_value(total // 3600)
        self.minutes = Adw.SpinRow.new_with_range(0, 59, 1)
        self.minutes.set_title("Minutes")
        self.minutes.set_value(total // 60 % 60)
        self.seconds = Adw.SpinRow.new_with_range(0, 59, 1)
        self.seconds.set_title("Seconds")
        self.seconds.set_value(total % 60)

        def chosen():
            return (int(self.hours.get_value()) * 3600 + int(self.minutes.get_value()) * 60
                    + int(self.seconds.get_value()))
        start = Adw.ButtonRow()
        start.add_css_class("suggested-action")
        start.connect("activated", lambda *_: self._start(seconds=chosen()))

        def describe(*_):
            n = chosen()
            box.set_subtitle(f"{format_duration(n)}, until {lights_out(n)}" if n else "Pick a length")
            start.set_title(f"Start, until {lights_out(n)}" if n else "Start")
            start.set_sensitive(n > 0)
        for row in (self.hours, self.minutes, self.seconds):
            row.connect("notify::value", describe)
            box.add_row(row)
        box.add_row(start)
        describe()
        custom.add(box)
        page.add(custom)

        opts = Adw.PreferencesGroup(title="When it ends")
        fade = Adw.SwitchRow(title="Fade Out", subtitle="Lower the volume gradually at the end",
                             active=bool(app.setting("sleep_fade")))
        fade.connect("notify::active", lambda r, _p: app.set_setting("sleep_fade", r.get_active()))
        fade_len = Adw.SpinRow.new_with_range(5, 300, 5)
        fade_len.set_title("Fade Length")
        fade_len.set_subtitle("Seconds")
        fade_len.set_value(float(app.setting("sleep_fade_seconds")))
        fade_len.connect("notify::value", lambda r, _p: app.set_setting("sleep_fade_seconds", int(r.get_value())))
        fade.bind_property("active", fade_len, "sensitive", GObject.BindingFlags.SYNC_CREATE)
        rewind = Adw.SpinRow.new_with_range(0, 600, 5)
        rewind.set_title("Rewind on Stop")
        rewind.set_subtitle("Seconds to go back, so you don't miss what you dozed through")
        rewind.set_value(float(app.setting("sleep_rewind_seconds")))
        rewind.connect("notify::value", lambda r, _p: app.set_setting("sleep_rewind_seconds", int(r.get_value())))
        whole = Adw.SwitchRow(title="Rewind the Whole Timer",
                              subtitle="Go back to where the timer started, to re-hear everything after you dozed off",
                              active=bool(app.setting("sleep_rewind_whole")))
        whole.connect("notify::active", lambda r, _p: app.set_setting("sleep_rewind_whole", r.get_active()))
        whole.bind_property("active", rewind, "sensitive",
                            GObject.BindingFlags.SYNC_CREATE | GObject.BindingFlags.INVERT_BOOLEAN)
        rows = [fade, fade_len, rewind, whole]
        if app.screen.available:
            end_dark = Adw.SwitchRow(title="Turn Off Screen and Keyboard Light",
                                     subtitle="They come back when you touch the keyboard or mouse",
                                     active=bool(app.setting("sleep_end_screen_off")))
            end_dark.connect("notify::active", lambda r, _p: app.set_setting("sleep_end_screen_off", r.get_active()))
            rows.append(end_dark)
        for row in rows:
            opts.add(row)
        page.add(opts)

        if app.screen.available:
            dark = Adw.PreferencesGroup(title="When it starts")
            screen = Adw.SwitchRow(title="Turn Off Screen and Keyboard Light",
                                   subtitle="They come back when you touch the keyboard or mouse",
                                   active=bool(app.setting("sleep_screen_off")))
            screen.connect("notify::active", lambda r, _p: app.set_setting("sleep_screen_off", r.get_active()))
            dark.add(screen)
            page.add(dark)

        toolbar.set_content(page)
        self.set_child(toolbar)

    def _start(self, minutes=None, seconds=None, chapter=False):
        if minutes:
            seconds = minutes * 60
        if chapter:
            self.app.sleep.start_end_of_chapter()
            self.app.set_setting("sleep_last", {"mode": "chapter"})
        elif seconds:
            self.app.sleep.start_seconds(seconds)
            last = {"mode": "duration", "seconds": seconds}
            if seconds % 60 == 0:
                last["minutes"] = seconds // 60      # highlights the matching preset next time
            self.app.set_setting("sleep_last", last)
        else:
            return
        self.close()
        if self.app.setting("sleep_screen_off"):
            self.app.screen.turn_off()


# --------------------------------------------------------------------------- #
# Cover picker
# --------------------------------------------------------------------------- #

class ResultTile(Gtk.FlowBoxChild):
    def __init__(self, result):
        super().__init__()
        self.result = result
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, css_classes=["cover-result"])
        self.picture = CoverImage(140)
        self.picture.set_cover(None, result.title, result.author)
        box.append(self.picture)
        box.append(Gtk.Label(label=result.title, xalign=0, ellipsize=3, max_width_chars=1, width_request=140,
                             css_classes=["row-title"]))
        box.append(Gtk.Label(label=result.author or "Unknown author", xalign=0, ellipsize=3, max_width_chars=1,
                             width_request=140, css_classes=["quiet"]))
        box.append(Gtk.Label(label=f"{int(result.score * 100)}% match, {result.source}", xalign=0, ellipsize=3,
                             max_width_chars=1, width_request=140, css_classes=["quiet"]))
        self.set_child(box)
        self.set_tooltip_text(f"{result.title}\n{result.author}\n{result.source}")
        run_in_thread(lambda: covers.fetch_image([result.thumb_url], min_bytes=200),
                      callback=self._show, error_callback=lambda _e: None)

    def _show(self, found):
        data, _mime = found
        try:
            self.picture.set_texture(Gdk.Texture.new_from_bytes(GLib.Bytes.new(data)), self.result.title)
        except GLib.Error:
            pass


class CoverPickerDialog(Adw.Dialog):
    def __init__(self, app, book):
        super().__init__(title="Find Cover", content_width=680, content_height=620)
        self.app = app
        self.book = book
        self._generation = 0
        toolbar = Adw.ToolbarView()
        header = Adw.HeaderBar(show_end_title_buttons=False, show_start_title_buttons=False)
        cancel = Gtk.Button(label="Cancel")
        cancel.connect("clicked", lambda *_: self.close())
        header.pack_start(cancel)
        self.apply = Gtk.Button(label="Use Cover", css_classes=["suggested-action"], sensitive=False)
        self.apply.connect("clicked", self._on_apply)
        header.pack_end(self.apply)
        toolbar.add_top_bar(header)

        search_box = Gtk.Box(spacing=6, margin_start=12, margin_end=12, margin_bottom=6)
        self.entry = Gtk.SearchEntry(hexpand=True, text=" ".join(filter(None, (book.title, book.author))))
        self.entry.connect("activate", lambda *_: self.search())
        search_box.append(self.entry)
        file_btn = Gtk.Button(icon_name="lectern-folder-open-symbolic", tooltip_text="Choose Image File…")
        file_btn.connect("clicked", lambda *_: self._choose_file())
        search_box.append(file_btn)
        toolbar.add_top_bar(search_box)

        self.stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
        self.stack.add_named(EmptyState("Looking for covers", "In iTunes, Open Library and Google Books.",
                                        Adw.Spinner(width_request=28, height_request=28), size=180), "loading")
        self.flow = Gtk.FlowBox(selection_mode=Gtk.SelectionMode.SINGLE, homogeneous=True, valign=Gtk.Align.START,
                                max_children_per_line=6, min_children_per_line=2, halign=Gtk.Align.CENTER, column_spacing=12,
                                row_spacing=12, margin_start=12, margin_end=12, margin_top=6, margin_bottom=12)
        self.flow.connect("selected-children-changed", lambda f: self.apply.set_sensitive(bool(f.get_selected_children())))
        self.flow.connect("child-activated", lambda *_: self._on_apply())
        self.stack.add_named(Gtk.ScrolledWindow(child=self.flow, hscrollbar_policy=Gtk.PolicyType.NEVER), "results")
        self.empty = EmptyState("No covers found", "Try different words, or choose an image file.", lit=False, size=180)
        self.stack.add_named(self.empty, "empty")
        retry = Gtk.Button(label="Try Again", css_classes=["pill"], halign=Gtk.Align.CENTER)
        retry.connect("clicked", lambda *_: self.search())
        self.stack.add_named(EmptyState("You're offline", "Cover search needs an internet connection.", retry,
                                        lit=False, size=180), "offline")
        toolbar.set_content(self.stack)
        self.set_child(toolbar)
        self.search()

    def search(self):
        query = self.entry.get_text().strip()
        if not query:
            return
        self._generation += 1
        gen = self._generation
        self.stack.set_visible_child_name("loading")
        title, author = self.book.title, self.book.author
        if query != " ".join(filter(None, (title, author))):
            title, author = query, ""
        run_in_thread(covers.search, title, author,
                      callback=lambda res: self._show(gen, res),
                      error_callback=lambda e: self._failed(gen, e))

    def _show(self, gen, results):
        if gen != self._generation:
            return
        self.flow.remove_all()
        for r in results:
            self.flow.append(ResultTile(r))
        self.stack.set_visible_child_name("results" if results else "empty")
        if results:
            self.flow.select_child(self.flow.get_child_at_index(0))

    def _failed(self, gen, error):
        if gen != self._generation:
            return
        self.stack.set_visible_child_name("offline" if isinstance(error, covers.NetworkError) else "empty")

    def _on_apply(self, *_):
        selected = self.flow.get_selected_children()
        if not selected:
            return
        result = selected[0].result
        self.apply.set_sensitive(False)
        self.stack.set_visible_child_name("loading")
        book = self.book

        def work():
            data, mime = covers.fetch_image(result.full_urls)
            return covers.save_to_cache(book.path, data, mime)

        def done(path):
            TEXTURES.invalidate(path)
            self.app.set_cover(book.id, path, "online")
            self.close()
            maybe_offer_embed(self.app, book.id)

        def failed(e):
            self.apply.set_sensitive(True)
            self.stack.set_visible_child_name("results")
            self.app.toast("Could not download that cover" + (", you seem to be offline"
                                                              if isinstance(e, covers.NetworkError) else ""))
        run_in_thread(work, callback=done, error_callback=failed)

    def _choose_file(self):
        choose_cover_file(self.app, self.book, parent=self.app.window, on_done=self.close)


def choose_cover_file(app, book, parent, on_done=None):
    dialog = Gtk.FileDialog(title="Choose Cover Image")
    filt = Gtk.FileFilter(name="Images")
    filt.add_mime_type("image/*")
    filters = Gio.ListStore.new(Gtk.FileFilter)
    filters.append(filt)
    dialog.set_filters(filters)
    dialog.set_initial_folder(Gio.File.new_for_path(book.folder))

    def finished(d, res):
        try:
            f = d.open_finish(res)
        except GLib.Error:
            return
        data = Path(f.get_path()).read_bytes()
        mime = covers.sniff_mime(data) or "image/jpeg"
        path = covers.save_to_cache(book.path, data, mime)
        app.set_cover(book.id, path, "user")
        if on_done:
            on_done()
        maybe_offer_embed(app, book.id)
    dialog.open(parent, None, finished)


def maybe_offer_embed(app, book_id):
    if app.setting("cover_embed"):
        book = app.db.get_book(book_id)
        if book:
            confirm_embed(app, book)


def confirm_embed(app, book):
    n = len(book.tracks)
    alert = Adw.AlertDialog(
        heading="Embed Cover Into Files?",
        body=f"This modifies {n} audio file{'s' if n != 1 else ''} of “{book.title}”. "
             "Lectern shows the cover either way.")
    alert.add_response("cancel", "Only Use in Lectern")
    alert.add_response("embed", "Embed")
    alert.set_response_appearance("embed", Adw.ResponseAppearance.SUGGESTED)
    alert.set_default_response("cancel")
    alert.connect("response", lambda _d, r: app.embed_cover(book) if r == "embed" else None)
    alert.present(app.window)


# --------------------------------------------------------------------------- #
# Edit metadata
# --------------------------------------------------------------------------- #

class EditBookDialog(Adw.Dialog):
    FIELDS = (("title", "Title"), ("author", "Author"), ("narrator", "Narrator"), ("series", "Series"),
              ("series_index", "Number in Series"), ("year", "Year"))

    def __init__(self, app, book):
        super().__init__(title="Edit Details", content_width=460)
        self.app = app
        self.book = book
        toolbar = Adw.ToolbarView()
        header = Adw.HeaderBar(show_end_title_buttons=False, show_start_title_buttons=False)
        cancel = Gtk.Button(label="Cancel")
        cancel.connect("clicked", lambda *_: self.close())
        header.pack_start(cancel)
        save = Gtk.Button(label="Save", css_classes=["suggested-action"])
        save.connect("clicked", self._save)
        header.pack_end(save)
        toolbar.add_top_bar(header)
        page = Adw.PreferencesPage()
        top = Adw.PreferencesGroup()
        cover = CoverImage(120)
        cover.set_book(book)
        cover.set_margin_bottom(6)
        top.add(cover)
        page.add(top)
        group = Adw.PreferencesGroup(description="Changes are stored in Lectern's library and survive rescans.")
        self.rows = {}
        for key, label in self.FIELDS:
            row = Adw.EntryRow(title=label, text=getattr(book, key) or "")
            group.add(row)
            self.rows[key] = row
        page.add(group)
        files = Adw.PreferencesGroup()
        self.write = Adw.SwitchRow(title="Also Write to Audio Files",
                                   subtitle="Update the tags inside the files as well")
        files.add(self.write)
        page.add(files)
        toolbar.set_content(page)
        self.set_child(toolbar)

    def _save(self, *_):
        fields = {k: r.get_text().strip() for k, r in self.rows.items()}
        changed = {k: v for k, v in fields.items() if v != (getattr(self.book, k) or "")}
        write = self.write.get_active()
        if not changed and not write:
            self.close()
            return
        if write:
            n = len(self.book.tracks)
            alert = Adw.AlertDialog(heading="Write Tags to Files?",
                                    body=f"This modifies {n} audio file{'s' if n != 1 else ''}.")
            alert.add_response("cancel", "Cancel")
            alert.add_response("write", "Write Tags")
            alert.set_response_appearance("write", Adw.ResponseAppearance.SUGGESTED)

            def resp(_d, r):
                if r == "write":
                    self.app.update_metadata(self.book, fields, write_files=True)
                    self.close()
            alert.connect("response", resp)
            alert.present(self)
        else:
            self.app.update_metadata(self.book, changed)
            self.close()


# --------------------------------------------------------------------------- #
# Preferences
# --------------------------------------------------------------------------- #

def _spin(title, subtitle, lo, hi, step, value, on_change):
    row = Adw.SpinRow.new_with_range(lo, hi, step)
    row.set_title(title)
    if subtitle:
        row.set_subtitle(subtitle)
    row.set_value(float(value))
    row.connect("notify::value", lambda r, _p: on_change(int(r.get_value())))
    return row


def _switch(title, subtitle, value, on_change):
    row = Adw.SwitchRow(title=title, subtitle=subtitle or "", active=bool(value))
    row.connect("notify::active", lambda r, _p: on_change(r.get_active()))
    return row


class _Swatch(Gtk.DrawingArea):
    """A theme in miniature: its background, a cover with a line of text, and the lamp's light."""

    def __init__(self, palette):
        super().__init__(content_width=96, content_height=58, hexpand=True)
        self.palette = palette
        self.set_draw_func(self._draw)

    def _draw(self, _area, cr, w, h):
        p = self.palette
        art.rounded_rect(cr, 0, 0, w, h, 7)
        cr.clip()
        colours = [art.rgb(c) for c in (p.bg, p.surface2, p.text, p.muted, p.accent, p.shade or p.accent)]
        bg, raised, text, muted, accent, shade = colours
        cr.set_source_rgb(*bg)
        cr.paint()
        art.rounded_rect(cr, 9, 10, h - 20, h - 20, 4)
        cr.set_source_rgb(*shade)
        cr.fill()
        x = h
        for y, width, colour, tall in ((13, .82, text, 5), (24, .55, muted, 4), (h - 17, 1, raised, 5)):
            art.rounded_rect(cr, x, y, (w - x - 9) * width, tall, 2.5)
            cr.set_source_rgb(*colour)
            cr.fill()
        art.rounded_rect(cr, x, h - 17, (w - x - 9) * .5, 5, 2.5)
        cr.set_source_rgb(*accent)
        cr.fill()


class ThemePicker(Gtk.FlowBox):
    def __init__(self, app):
        super().__init__(selection_mode=Gtk.SelectionMode.NONE, homogeneous=True, min_children_per_line=2,
                         max_children_per_line=4, column_spacing=6, row_spacing=6)
        manager = Adw.StyleManager.get_default()
        own = themes.by_id(themes.DEFAULT, manager.get_dark())
        plain = themes.Palette("system", "System", "Follow your desktop's light/dark and accent colour",
                               "#000000", "#242428", "#303036", "#46464E", "#46464E", "#FFFFFF", "#A8A8B0",
                               "#8AB4F8", "#000000", "#8FD6A0")
        first = None
        for p in (own, plain) + themes.PALETTES:
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=5)
            box.append(_Swatch(p))
            box.append(Gtk.Label(label=p.name, ellipsize=3))
            b = Gtk.ToggleButton(child=box, css_classes=["flat", "swatch"], tooltip_text=p.blurb)
            if first is None:
                first = b
            else:
                b.set_group(first)
            b.set_active(app.setting("theme") == p.id)
            b.connect("toggled", lambda b, tid=p.id: b.get_active() and app.set_theme(tid))
            self.append(b)


class PreferencesDialog(Adw.PreferencesDialog):
    def __init__(self, app, window):
        super().__init__(search_enabled=False)
        self.app = app
        self.window = window
        s, setv = app.setting, app.set_setting

        page = Adw.PreferencesPage(title="Playback", icon_name="media-playback-start-symbolic")
        skip = Adw.PreferencesGroup(title="Skip Buttons")

        def set_skip(key, v):
            setv(key, v)
            window.now_playing.update_skip_labels()
        skip.add(_spin("Skip Back", "Seconds", 5, 300, 5, s("skip_back"), lambda v: set_skip("skip_back", v)))
        skip.add(_spin("Skip Forward", "Seconds", 5, 300, 5, s("skip_forward"), lambda v: set_skip("skip_forward", v)))
        skip.add(_spin("Fine Skip", "Seconds, for the small buttons and Shift+arrow keys", 5, 300, 5,
                       s("fine_skip"), lambda v: set_skip("fine_skip", v)))
        page.add(skip)
        resume = Adw.PreferencesGroup(title="Resuming",
                                      description="Go back a little when you return after a long break.")
        resume.add(_switch("Rewind After Long Pauses", None, s("rewind_on_resume"),
                           lambda v: setv("rewind_on_resume", v)))
        resume.add(_spin("Pause Length", "Minutes before rewinding kicks in", 1, 720, 1,
                         s("rewind_after_minutes"), lambda v: setv("rewind_after_minutes", v)))
        resume.add(_spin("Rewind By", "Seconds", 5, 300, 5, s("rewind_seconds"), lambda v: setv("rewind_seconds", v)))
        page.add(resume)
        sleep = Adw.PreferencesGroup(title="Sleep Timer")
        sleep.add(_switch("Fade Out", "Lower the volume gradually before stopping", s("sleep_fade"),
                          lambda v: setv("sleep_fade", v)))
        sleep.add(_spin("Fade Length", "Seconds", 5, 300, 5, s("sleep_fade_seconds"),
                        lambda v: setv("sleep_fade_seconds", v)))
        sleep.add(_spin("Rewind When Timer Ends", "Seconds", 0, 600, 5, s("sleep_rewind_seconds"),
                        lambda v: setv("sleep_rewind_seconds", v)))
        if app.screen.available:
            sleep.add(_switch("Screen and Keyboard Light Off When Timer Ends",
                              "Back on when you touch the keyboard or mouse", s("sleep_end_screen_off"),
                              lambda v: setv("sleep_end_screen_off", v)))
            sleep.add(_switch("Screen and Keyboard Light Off When Timer Starts", None, s("sleep_screen_off"),
                              lambda v: setv("sleep_screen_off", v)))
        page.add(sleep)
        general = Adw.PreferencesGroup(title="Window")
        general.add(_switch("Keep Playing When Closed", "Closing the window while a book plays keeps it playing; "
                            "use media keys or reopen Lectern", s("background_playback"),
                            lambda v: setv("background_playback", v)))
        page.add(general)
        self.add(page)

        page = Adw.PreferencesPage(title="Look", icon_name="applications-graphics-symbolic")
        look = Adw.PreferencesGroup(title="Colours")
        look.add(ThemePicker(app))
        page.add(look)
        self.add(page)

        page = Adw.PreferencesPage(title="Library", icon_name="folder-music-symbolic")
        self.folders = Adw.PreferencesGroup(title="Library Folders",
                                            description="Watched for new, moved and removed books.")
        self._folder_rows = []
        page.add(self.folders)
        self._fill_folders()
        actions = Adw.PreferencesGroup()
        rescan = Adw.ButtonRow(title="Rescan Library", start_icon_name="view-refresh-symbolic")
        rescan.connect("activated", lambda *_: app.rescan(full=True))
        actions.add(rescan)
        page.add(actions)

        art = Adw.PreferencesGroup(title="Cover Art", description="Searches iTunes, Open Library and Google Books.")
        art.add(_switch("Find Missing Covers Online", "Search for covers when books without art are imported",
                        s("cover_auto_fetch"), lambda v: setv("cover_auto_fetch", v)))
        art.add(_switch("Automatically Pick Best Match", "Otherwise use “Find Cover” to choose yourself",
                        s("cover_auto_pick"), lambda v: setv("cover_auto_pick", v)))
        art.add(_switch("Offer to Embed Covers Into Files", "Ask after choosing a cover; files are never "
                        "changed without asking", s("cover_embed"), lambda v: setv("cover_embed", v)))
        page.add(art)
        self.add(page)

    def _fill_folders(self):
        for row in self._folder_rows:
            self.folders.remove(row)
        self._folder_rows = []
        for path in self.app.db.folders():
            row = Adw.ActionRow(title=GLib.markup_escape_text(path.replace(str(Path.home()), "~", 1)))
            row.add_prefix(Gtk.Image(icon_name="folder-symbolic"))
            remove = Gtk.Button(icon_name="user-trash-symbolic", valign=Gtk.Align.CENTER,
                                css_classes=["flat"], tooltip_text="Remove From Library")
            remove.connect("clicked", lambda _b, p=path: self._remove(p))
            row.add_suffix(remove)
            self.folders.add(row)
            self._folder_rows.append(row)
        add = Adw.ButtonRow(title="Add Folder…", start_icon_name="list-add-symbolic")
        add.connect("activated", lambda *_: self.window.choose_folder(on_done=self._fill_folders))
        self.folders.add(add)
        self._folder_rows.append(add)

    def _remove(self, path):
        alert = Adw.AlertDialog(heading="Remove Folder?",
                                body="Its books disappear from the library. Your files are not touched.")
        alert.add_response("cancel", "Cancel")
        alert.add_response("remove", "Remove")
        alert.set_response_appearance("remove", Adw.ResponseAppearance.DESTRUCTIVE)

        def resp(_d, r):
            if r == "remove":
                self.app.remove_folder(path)
                self._fill_folders()
        alert.connect("response", resp)
        alert.present(self)


# --------------------------------------------------------------------------- #
# Listening statistics
# --------------------------------------------------------------------------- #

class _Shelf(Gtk.DrawingArea):
    """The last two weeks as books on a shelf: one spine a day, as tall as the time listened."""

    def __init__(self, days):
        super().__init__(content_height=176, hexpand=True)
        self.days = days
        self.set_draw_func(self._draw)
        self.update_property([Gtk.AccessibleProperty.LABEL],
                             ["Listening time per day, last two weeks: " +
                              ", ".join(f"{d.strftime('%a %d')}: {int(s // 60)} min" for d, s in days)])

    def _draw(self, _area, cr, w, h):
        fg = self.get_color()
        text = (fg.red, fg.green, fg.blue)
        label_h, top, board = 20, 20, 5
        floor = h - label_h - board
        peak = max([s for _, s in self.days] + [1800])  # at least a 30 min scale
        n = len(self.days)
        slot = w / n
        book_w = min(34, slot * 0.78)
        layout = self.create_pango_layout("")
        accent = art.rgb(LAMP.palette.accent) if LAMP.palette else LAMP.shade
        spines = (LAMP.shade, art.mix(LAMP.shade, LAMP.metal, 0.55), art.mix(LAMP.shade, (0, 0, 0), 0.30),
                  art.mix(LAMP.metal, (0, 0, 0), 0.25))
        best = max(range(n), key=lambda i: self.days[i][1])
        for i, (day, secs) in enumerate(self.days):
            today = i == n - 1
            x = i * slot + (slot - book_w) / 2
            bh = (floor - top) * secs / peak
            if secs > 0:
                bh = max(bh, 7)
                colour = accent if today else spines[(i * 7 + 3) % 4]
                art.rounded_rect(cr, x, floor - bh, book_w, bh + 3, 3)
                cr.save()
                cr.clip()
                cr.set_source_rgb(*colour)
                cr.paint()
                cr.set_source_rgba(1, 1, 1, 0.28)          # bands on the spine
                if bh > 34:
                    cr.rectangle(x, floor - bh + 8, book_w, 3)
                    cr.rectangle(x, floor - 13, book_w, 3)
                    cr.fill()
                cr.restore()
            if secs > 0 and (today or i == best):
                minutes = int(secs // 60)
                layout.set_text(f"{minutes // 60}:{minutes % 60:02d}" if minutes >= 60 else f"{minutes}m", -1)
                _ink, r = layout.get_pixel_extents()
                cr.move_to(x + (book_w - r.width) / 2, floor - bh - r.height - 1)
                cr.set_source_rgb(*text)
                PangoCairo.show_layout(cr, layout)
            layout.set_text(day.strftime("%a")[0], -1)
            _ink, r = layout.get_pixel_extents()
            cr.move_to(i * slot + (slot - r.width) / 2, h - label_h + 3)
            cr.set_source_rgba(*text, 1.0 if today else 0.75)
            PangoCairo.show_layout(cr, layout)
        cr.set_source_rgba(*text, 0.30)
        art.rounded_rect(cr, 0, floor, w, board, 2)
        cr.fill()


class StatsDialog(Adw.Dialog):
    def __init__(self, app):
        super().__init__(title="Listening Stats", content_width=520)
        db = app.db
        today = dt.date.today()
        by_day = db.listening_by_day((today - dt.timedelta(days=30)).isoformat())
        days = stats.last_days(by_day, 14, today)
        week = sum(s for d, s in days[-7:])
        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        lead = Adw.PreferencesGroup()
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        box.append(Gtk.Label(label=stats.hours_minutes(week), xalign=0, css_classes=["stat-lead", "numeric"]))
        box.append(Gtk.Label(label=f"this week, {stats.hours_minutes(by_day.get(today.isoformat(), 0))} of it today",
                             xalign=0, wrap=True, css_classes=["numeric"]))
        box.append(_Shelf(days))
        if not any(s for _, s in days):
            box.append(Gtk.Label(label="Each day you listen puts a book on this shelf.", xalign=0, wrap=True,
                                 css_classes=["quiet"], margin_top=8))
        lead.add(box)
        page.add(lead)

        streak = stats.streak(db.listening_days(), today)
        finished = db.finished_count()
        facts = Gtk.Box(homogeneous=True, spacing=12)
        for value, label in ((str(streak), "day in a row" if streak == 1 else "days in a row"),
                             (str(finished), "book finished" if finished == 1 else "books finished"),
                             (stats.hours_minutes(db.listening_total()), "in total")):
            cell = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
            cell.append(Gtk.Label(label=value, xalign=0, css_classes=["stat-value", "numeric"], wrap=True))
            cell.append(Gtk.Label(label=label, xalign=0, css_classes=["quiet"], wrap=True))
            facts.append(cell)
        group = Adw.PreferencesGroup()
        group.add(facts)
        page.add(group)

        top = db.listening_by_book(5)
        if top:
            books = Adw.PreferencesGroup(title="Most listened")
            for book_id, title, secs in top:
                row = Adw.ActionRow(title=GLib.markup_escape_text(title))
                cover = CoverImage(40, css="small")
                cover.set_valign(Gtk.Align.CENTER)
                book = db.get_book(book_id)
                cover.set_cover(book.cover_path if book else None, title, book.author if book else "")
                row.add_prefix(cover)
                row.add_suffix(Gtk.Label(label=stats.hours_minutes(secs), css_classes=["quiet", "numeric"]))
                books.add(row)
            page.add(books)
        toolbar.set_content(page)
        self.set_child(toolbar)
