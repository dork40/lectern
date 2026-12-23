"""Small widgets shared by the library header and the now-playing view."""
from gi.repository import Adw, GLib, Gtk

from ..audiofx import EQ_LABELS, PITCH_RANGE, TONE_RANGE, EffectSettings
from ..util import format_time

SPEED_PRESETS = (0.8, 1.0, 1.25, 1.5, 1.75, 2.0)


class SkipButton(Gtk.Button):
    """Circular-arrow button with the (configurable) skip length drawn inside. fine=True is the smaller pair."""

    def __init__(self, app, forward, css_classes=(), fine=False):
        super().__init__(css_classes=["circular", "flat", "skip", *css_classes], valign=Gtk.Align.CENTER)
        self.app = app
        self.forward = forward
        self.fine = fine
        overlay = Gtk.Overlay(child=Gtk.Image(icon_name="lectern-forward-symbolic" if forward
                                              else "lectern-rewind-symbolic"))
        self.number = Gtk.Label(css_classes=["skip-seconds", "numeric"], halign=Gtk.Align.CENTER,
                                valign=Gtk.Align.CENTER, can_target=False)
        overlay.add_overlay(self.number)
        self.set_child(overlay)
        self.connect("clicked", lambda *_: app.player.skip(self.seconds if forward else -self.seconds))
        self.refresh()

    @property
    def seconds(self):
        if self.fine:
            return float(self.app.setting("fine_skip"))
        return float(self.app.setting("skip_forward" if self.forward else "skip_back"))

    def refresh(self):
        n = int(self.seconds)
        self.number.set_label(f"{n // 60}m" if n >= 60 and n % 60 == 0 else str(n))
        verb = "Forward" if self.forward else "Back"
        amount = f"{n // 60} Minute{'s' if n >= 120 else ''}" if n >= 60 and n % 60 == 0 else f"{n} Seconds"
        key = ("Shift+" if self.fine else "") + ("→" if self.forward else "←")
        self.set_tooltip_text(f"{verb} {amount} ({key})")


class ToolFace(Gtk.Box):
    """What the tool buttons under the transport show: an icon (or a value) above its name."""

    def __init__(self, caption, icon=None, value=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=3, halign=Gtk.Align.CENTER,
                         valign=Gtk.Align.CENTER)
        if icon:
            self.top = Gtk.Image(icon_name=icon, height_request=20)
        else:
            self.top = Gtk.Label(label=value or "", css_classes=["tool-value", "numeric"], height_request=20)
        self.append(self.top)
        self.append(Gtk.Label(label=caption, css_classes=["tool-caption"]))


def fmt_rate(rate):
    return f"{rate:.2f}".rstrip("0").rstrip(".") + "×" if rate % 1 else f"{rate:.1f}×"


class TimerIndicator(Gtk.Stack):
    """Moon button when idle; live countdown with +5 min and cancel while running."""

    def __init__(self, app):
        super().__init__(transition_type=Gtk.StackTransitionType.CROSSFADE, hhomogeneous=False,
                         interpolate_size=True, valign=Gtk.Align.CENTER)
        self.app = app
        idle = Gtk.Button(icon_name="lectern-sleep-symbolic", action_name="app.sleep-timer",
                          tooltip_text="Sleep Timer (Ctrl+T)")
        self.add_named(idle, "idle")

        self.extend = Gtk.Button(label="+5", action_name="app.sleep-extend",
                                 tooltip_text="Add 5 Minutes", css_classes=["flat", "timer-extend"])
        running = Gtk.Box(css_classes=["timer-pill"], spacing=2)
        self.label = Gtk.Label(css_classes=["numeric", "timer-label"])
        open_btn = Gtk.Button(action_name="app.sleep-timer", tooltip_text="Change Sleep Timer",
                              css_classes=["flat", "timer-open"])
        content = Gtk.Box(spacing=6)
        content.append(Gtk.Image(icon_name="lectern-sleep-symbolic"))
        content.append(self.label)
        open_btn.set_child(content)
        running.append(open_btn)
        running.append(self.extend)
        self.cancel = Gtk.Button(icon_name="window-close-symbolic", action_name="app.sleep-cancel",
                                 tooltip_text="Cancel Sleep Timer", css_classes=["flat", "circular"])
        running.append(self.cancel)
        self.add_named(running, "running")

        app.sleep.connect("changed", lambda *_: self._sync())
        app.sleep.connect("tick", lambda _t, remaining: self._show(remaining))
        self._sync()

    def _sync(self):
        timer = self.app.sleep
        self.set_visible_child_name("running" if timer.active else "idle")
        if timer.active:
            self._show(timer.remaining() or 0)

    def _show(self, remaining):
        text = format_time(remaining)
        if self.app.sleep.mode == "chapter":
            text = f"Chapter end · {text}" if self.extend.get_visible() else text
        self.label.set_label(text)


class SpeedButton(Gtk.MenuButton):
    def __init__(self, app):
        super().__init__(tooltip_text="Playback Speed", valign=Gtk.Align.CENTER, css_classes=["flat", "tool"])
        self.app = app
        self.face = ToolFace("Speed", value="1.0×")
        self.set_child(self.face)
        self._syncing = False
        self.scale = None
        pop = Gtk.Popover()
        pop.connect("show", lambda *_: self.scale is None and self._build(pop))      # built when first opened
        self.set_popover(pop)
        app.player.connect("rate-changed", lambda *_: self._sync())
        self._sync()

    def _build(self, pop):
        app = self.app
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, margin_top=12, margin_bottom=12,
                      margin_start=12, margin_end=12, width_request=280)
        self.value_label = Gtk.Label(css_classes=["title-2", "numeric"])
        box.append(self.value_label)
        self.scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0.5, 3.0, 0.05)
        self.scale.set_draw_value(False)
        for mark in (1.0, 1.5, 2.0, 2.5):
            self.scale.add_mark(mark, Gtk.PositionType.BOTTOM, None)
        self.scale.connect("value-changed", self._on_scale)
        box.append(self.scale)
        presets = Gtk.FlowBox(selection_mode=Gtk.SelectionMode.NONE, max_children_per_line=6,
                              min_children_per_line=3, homogeneous=True, column_spacing=6, row_spacing=6)
        for r in SPEED_PRESETS:
            b = Gtk.Button(label=fmt_rate(r), css_classes=["pill", "small-pill"])
            b.connect("clicked", lambda _b, r=r: self.app.set_rate(r))
            presets.append(b)
        box.append(presets)
        if app.player.can_skip_silence:
            group = Gtk.ListBox(css_classes=["boxed-list"], selection_mode=Gtk.SelectionMode.NONE)
            skip = Adw.SwitchRow(title="Skip Silence", subtitle="Shorten long pauses",
                                 active=bool(app.setting("skip_silence")))
            skip.connect("notify::active", lambda r, _p: app.set_skip_silence(r.get_active()))
            group.append(skip)
            box.append(group)
        pop.set_child(box)
        self._sync()

    def _sync(self):
        rate = self.app.player.rate
        self.face.top.set_label(fmt_rate(rate))
        if self.scale is None:
            return
        self._syncing = True
        self.scale.set_value(rate)
        self._syncing = False
        self.value_label.set_label(fmt_rate(rate))

    def _on_scale(self, scale):
        if not self._syncing:
            self.app.set_rate(round(scale.get_value() * 20) / 20)


class AudioButton(Gtk.MenuButton):
    """Volume boost, voice clarity, night mode; global or per book."""

    def __init__(self, app):
        super().__init__(tooltip_text="Audio Boost & Effects", valign=Gtk.Align.CENTER,
                         css_classes=["flat", "tool"])
        self.set_child(ToolFace("Sound", icon="audio-volume-high-symbolic"))
        self.app = app
        self._syncing = False
        self.boost = None
        pop = Gtk.Popover()
        pop.connect("show", lambda *_: self._build(pop) if self.boost is None else self._sync())      # built when first opened
        self.set_popover(pop)
        app.player.connect("book-changed", lambda *_: self._sync())
        self._sync()

    def _build(self, pop):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin_top=12, margin_bottom=12,
                      margin_start=12, margin_end=12, width_request=320)
        head = Gtk.Box(spacing=6)
        head.append(Gtk.Label(label="Volume Boost", xalign=0, hexpand=True, css_classes=["heading"]))
        self.boost_label = Gtk.Label(css_classes=["numeric", "dim-label"])
        head.append(self.boost_label)
        box.append(head)
        self.boost = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 100, 300, 5)
        self.boost.set_draw_value(False)
        for m in (100, 150, 200, 250, 300):
            self.boost.add_mark(m, Gtk.PositionType.BOTTOM, f"{m}%" if m in (100, 200, 300) else None)
        self.boost.connect("value-changed", self._changed)
        box.append(self.boost)

        group = Gtk.ListBox(css_classes=["boxed-list"], selection_mode=Gtk.SelectionMode.NONE, margin_top=6)
        self.clarity = Adw.SwitchRow(title="Voice Clarity", subtitle="Lift speech, cut low rumble")
        self.night = Adw.SwitchRow(title="Night Mode", subtitle="Even out quiet and loud passages")
        self.per_book = Adw.SwitchRow(title="Only for This Book", subtitle="Otherwise applies to all books")
        for row in (self.clarity, self.night, self.per_book):
            row.connect("notify::active", self._changed)
            group.append(row)
        box.append(group)

        # Tone: pitch, bass, treble and a six-band equalizer (as on Lectern for Android)
        tone_head = Gtk.Box(spacing=6, margin_top=12)
        tone_head.append(Gtk.Label(label="Tone", xalign=0, hexpand=True, css_classes=["heading"]))
        self.reset_tone = Gtk.Button(label="Reset", css_classes=["flat"], valign=Gtk.Align.CENTER)
        self.reset_tone.connect("clicked", self._on_reset_tone)
        tone_head.append(self.reset_tone)
        box.append(tone_head)
        self._syncing = True
        self.pitch = self._tone_slider(box, "Pitch", "Deeper or higher voice, same speed",
                                       -PITCH_RANGE, PITCH_RANGE, 0.5, self._fmt_pitch)
        self.bass = self._tone_slider(box, "Bass", None, -TONE_RANGE, TONE_RANGE, 1, self._fmt_db)
        self.treble = self._tone_slider(box, "Treble", None, -TONE_RANGE, TONE_RANGE, 1, self._fmt_db)
        eq_group = Gtk.ListBox(css_classes=["boxed-list"], selection_mode=Gtk.SelectionMode.NONE, margin_top=10)
        self.eq_on = Adw.SwitchRow(title="Equalizer", subtitle="Six bands, tuned to your ears or headphones")
        self.eq_on.connect("notify::active", self._changed)
        eq_group.append(self.eq_on)
        box.append(eq_group)
        self.eq_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.eq = [self._tone_slider(self.eq_box, label, None, -TONE_RANGE, TONE_RANGE, 1, self._fmt_db,
                                     compact=True) for label in EQ_LABELS]
        box.append(self.eq_box)

        scroll = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True,
                                    max_content_height=620, child=box)
        pop.set_child(scroll)
        self._sync()

    def _tone_slider(self, box, title, detail, lo, hi, step, fmt, compact=False):
        head = Gtk.Box(spacing=6, margin_top=2 if compact else 8)
        text = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True)
        text.append(Gtk.Label(label=title, xalign=0, css_classes=["caption"] if compact else []))
        if detail:
            text.append(Gtk.Label(label=detail, xalign=0, css_classes=["caption", "dim-label"]))
        head.append(text)
        value = Gtk.Label(css_classes=["numeric", "dim-label"], valign=Gtk.Align.CENTER)
        head.append(value)
        box.append(head)
        scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, lo, hi, step)
        scale.set_draw_value(False)
        scale.set_digits(1 if step < 1 else 0)
        scale.add_mark(0, Gtk.PositionType.BOTTOM, None)
        scale.set_has_origin(False)   # centred controls: no fill from the left end
        scale.value_label = value
        scale.fmt = fmt

        def changed(s):
            snapped = round(s.get_value() / step) * step
            if abs(snapped - s.get_value()) > 1e-6:
                s.set_value(snapped)   # re-enters with the snapped value
                return
            s.value_label.set_label(s.fmt(snapped))
            self._changed()
        scale.connect("value-changed", changed)
        box.append(scale)
        return scale

    @staticmethod
    def _fmt_db(v):
        v = int(round(v))
        return "0 dB" if v == 0 else f"{v:+d} dB"

    @staticmethod
    def _fmt_pitch(v):
        if abs(v) < 0.01:
            return "Natural"
        return f"{v:+.0f} st" if float(v).is_integer() else f"{v:+.1f} st"

    def _on_reset_tone(self, *_):
        self._syncing = True
        for s in (self.pitch, self.bass, self.treble, *self.eq):
            s.set_value(0)
        self._syncing = False
        self._changed()

    def _sync(self):
        settings, per_book = self.app.effects_for(self.app.player.book)
        self._update_label(settings)
        if self.boost is None:
            return
        self._syncing = True
        self.boost.set_value(settings.boost * 100)
        self.clarity.set_active(settings.voice_clarity)
        self.night.set_active(settings.night_mode)
        self.pitch.set_value(settings.pitch)
        self.bass.set_value(settings.bass)
        self.treble.set_value(settings.treble)
        self.eq_on.set_active(settings.eq_on)
        for s, g in zip(self.eq, settings.eq):
            s.set_value(g)
        for s in (self.pitch, self.bass, self.treble, *self.eq):
            s.value_label.set_label(s.fmt(s.get_value()))
        self.eq_box.set_visible(settings.eq_on)
        self.reset_tone.set_visible(not settings.tone_neutral)
        self.per_book.set_active(per_book)
        self.per_book.set_sensitive(self.app.player.book is not None)
        self._syncing = False

    def _update_label(self, settings):
        if self.boost is not None:
            self.boost_label.set_label(f"{round(settings.boost * 100)}%")
        if settings.active:
            self.add_css_class("accent")
        else:
            self.remove_css_class("accent")

    def _changed(self, *_):
        if self._syncing:
            return
        settings = EffectSettings(boost=self.boost.get_value() / 100, voice_clarity=self.clarity.get_active(),
                                  night_mode=self.night.get_active(), pitch=round(self.pitch.get_value() * 2) / 2,
                                  bass=int(round(self.bass.get_value())), treble=int(round(self.treble.get_value())),
                                  eq=tuple(int(round(s.get_value())) for s in self.eq), eq_on=self.eq_on.get_active())
        self.app.set_effects(settings, self.per_book.get_active())
        self.eq_box.set_visible(settings.eq_on)
        self.reset_tone.set_visible(not settings.tone_neutral)
        self._update_label(settings)


class CastButton(Gtk.MenuButton):
    """Pick where to play: this computer, a Chromecast, a Roku TV or a DLNA renderer."""

    def __init__(self, app):
        super().__init__(icon_name="lectern-cast-symbolic", tooltip_text="Play On…", valign=Gtk.Align.CENTER)
        self.app = app
        self._connecting = None
        pop = Gtk.Popover()
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin_top=10, margin_bottom=10,
                      margin_start=10, margin_end=10, width_request=330)
        box.append(Gtk.Label(label="Play On", xalign=0, css_classes=["heading"], margin_start=6))
        self.list = Gtk.ListBox(css_classes=["boxed-list"], selection_mode=Gtk.SelectionMode.NONE)
        self.list.connect("row-activated", self._activated)
        box.append(self.list)
        self.note = Gtk.Label(wrap=True, xalign=0, css_classes=["caption", "dim-label"], margin_start=6,
                              margin_end=6, max_width_chars=40)
        box.append(self.note)
        pop.set_child(box)
        pop.connect("show", self._on_show)
        self.set_popover(pop)
        cast = app.cast
        cast.connect("devices-changed", lambda *_: self._fill())
        cast.connect("connecting", self._on_connecting)
        cast.connect("connected", lambda *_: self._done_connecting())
        cast.connect("failed", lambda *_: self._done_connecting())
        app.player.connect("casting-changed", lambda *_: self._sync())
        self._sync()

    def _on_show(self, *_):
        self.app.cast.discover()
        self._fill()

    def _on_connecting(self, _mgr, name):
        self._connecting = name
        self._fill()

    def _done_connecting(self):
        self._connecting = None
        self._fill()
        self.get_popover().popdown()

    def _sync(self):
        if self.app.player.casting:
            self.add_css_class("accent")
        else:
            self.remove_css_class("accent")
        self._fill()

    def _row(self, title, subtitle, icon, active, target, busy=False):
        row = Adw.ActionRow(title=GLib.markup_escape_text(title), activatable=not active and not busy)
        if subtitle:
            row.set_subtitle(GLib.markup_escape_text(subtitle))
        row.add_prefix(Gtk.Image(icon_name=icon))
        if busy:
            row.add_suffix(Adw.Spinner())
        elif active:
            row.add_suffix(Gtk.Image(icon_name="lectern-finished-symbolic", css_classes=["accent"]))
        row.target = target
        return row

    def _fill(self):
        self.list.remove_all()
        p = self.app.player
        current = p.cast_name
        self.list.append(self._row("This Computer", None, "lectern-speakers-symbolic", current is None, "local"))
        devices = self.app.cast.devices()
        for d in devices:
            self.list.append(self._row(d.name, d.subtitle, d.icon, d.name == current, d,
                                       busy=d.name == self._connecting))
        if self.app.cast.scanning or not devices:
            text = "Looking for TVs and speakers…" if self.app.cast.scanning else "No TVs or speakers found"
            searching = Adw.ActionRow(title=text, activatable=False, sensitive=False)
            if self.app.cast.scanning:
                searching.add_suffix(Adw.Spinner())
            self.list.append(searching)
        notes = ["Chromecast, Google TV, Roku TVs and DLNA/UPnP devices (smart TVs, Sonos, Kodi) are supported."]
        if p.casting and not p.cast_supports_effects:
            notes = ["Audio boost and effects don't apply on Chromecast."]
        self.note.set_label(" ".join(notes))

    def _activated(self, _lb, row):
        target = getattr(row, "target", None)
        if target == "local":
            self.app.stop_casting()
            self.get_popover().popdown()
        elif target is not None:
            self.app.cast_to(target)
