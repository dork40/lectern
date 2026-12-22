"""Features carried over from Lectern for Android: tone controls, chapter files and credits naming,
the jump catcher and colour themes."""
import gi

gi.require_version("Gst", "1.0")
from gi.repository import Gst  # noqa: E402

from lectern import metadata, themes  # noqa: E402
from lectern.audiofx import EffectSettings, EffectsChain, pitch_factor  # noqa: E402
from lectern.jumps import JumpLogic  # noqa: E402

Gst.init(None)


# ------------------------------------------------------------------ tone
def test_tone_round_trip_and_clamps():
    s = EffectSettings(pitch=-2.5, bass=4, treble=-3, eq=(1, 2, 3, -4, 5, -6), eq_on=True)
    assert EffectSettings.from_dict(s.to_dict()) == s
    wild = EffectSettings.from_dict({"pitch": 40, "bass": -99, "treble": "7", "eq": [50, 0, 0, 0, 0, 0], "eq_on": 1})
    assert wild.pitch == 6.0 and wild.bass == -12 and wild.treble == 7 and wild.eq[0] == 12


def test_old_settings_load_neutral():
    s = EffectSettings.from_dict({"boost": 1.5, "voice_clarity": True, "night_mode": False})
    assert s.tone_neutral and s.eq == (0,) * 6 and s.pitch == 0


def test_eq_switch_off_keeps_curve_but_applies_nothing():
    s = EffectSettings(eq=(3, 0, 0, 0, 0, 0), eq_on=False)
    assert s.tone_neutral and s.eq_gains() == (0,) * 6 and not s.active
    assert EffectSettings(eq=(3, 0, 0, 0, 0, 0), eq_on=True).active


def test_pitch_factor():
    assert pitch_factor(0) == 1.0
    assert abs(pitch_factor(12) - 2.0) < 1e-9


def test_chain_applies_tone():
    fx = EffectsChain(use_ladspa=False)
    if fx.shifter is None or fx.tone is None:
        return  # gst-plugins-bad's pitch / equalizer-nbands missing
    fx.apply(EffectSettings(pitch=2, bass=5, treble=-4, eq=(1, 2, 3, 4, 5, 6), eq_on=True))
    assert abs(fx.shifter.get_property("pitch") - pitch_factor(2)) < 1e-6
    gains = [fx.tone.get_child_by_index(i).get_property("gain") for i in range(8)]
    assert gains == [5, 1, 2, 3, 4, 5, 6, -4]
    fx.apply(EffectSettings())
    assert fx.shifter.get_property("pitch") == 1.0
    assert all(fx.tone.get_child_by_index(i).get_property("gain") == 0 for i in range(8))


# --------------------------------------------------------------- chapters
def test_chapters_text_minutes_past_99():
    assert metadata.parse_chapters_text("99:00 Nine\n100:00 Ten\n1250:15.5 Last") == [
        (5940.0, "Nine"), (6000.0, "Ten"), (75015.5, "Last")]


def test_chapters_file_saved_by_notepad_keeps_its_first_chapter(tmp_path):
    f = tmp_path / "chapters.txt"
    f.write_bytes("\ufeff0:00 Prologue\r\n1:00 One\r\n".encode())
    assert metadata.read_chapters_file(str(f)) == [(0.0, "Prologue"), (60.0, "One")]


def test_parse_chapters_text():
    text = "0:00:00.000 Opening\n1:02:03.5 Chapter Two\n  12:30 Short form\nnot a line\n"
    assert metadata.parse_chapters_text(text) == [(0.0, "Opening"), (3723.5, "Chapter Two"), (750.0, "Short form")]


def test_find_chapters_file(tmp_path):
    book = tmp_path / "My Book.mp3"
    book.write_bytes(b"")
    assert metadata.find_chapters_file(str(book)) is None
    (tmp_path / "chapters.txt").write_text("0:00 A\n")
    assert metadata.find_chapters_file(str(book)) is None           # shared folder: only <book>.chapters.txt
    assert metadata.find_chapters_file(str(book), exclusive=True).endswith("chapters.txt")
    (tmp_path / "my book.CHAPTERS.txt").write_text("0:00 A\n")
    assert metadata.find_chapters_file(str(book)).endswith("my book.CHAPTERS.txt")


def test_name_credits_renumbers_audible_style_marks():
    starts = [0, 18.8, 145.9, 1369.9, 2500, 3600]
    chapters = [(s, f"Chapter {i + 1}") for i, s in enumerate(starts)]
    named = metadata.name_credits(chapters, 3650)
    assert [t for _s, t in named] == ["Opening credits", "Introduction", "Chapter 1", "Chapter 2",
                                      "Chapter 3", "End credits"]


def test_name_credits_leaves_real_titles_alone():
    chapters = [(0, "Prologue"), (20, "The Road"), (900, "Chapter 3"), (2000, "Chapter 4"), (3600, "Fin")]
    assert metadata.name_credits(chapters, 3650) == chapters


# ----------------------------------------------------------- jump catcher
def test_jump_catcher():
    j = JumpLogic()
    assert j.sample(0, 100, True) == 0          # first sample: nothing to compare
    assert j.sample(1, 101, True) == 0          # normal playback
    assert j.sample(2, 160, True) > 50          # skipped ahead on its own
    j.seeked(3.0)
    assert j.sample(3.2, 500, True) == 0        # our own seek explains it
    assert j.sample(4.5, 501.3, True) == 0
    assert j.sample(5.5, 502.8, True, rate=1.5) == 0  # faster speed is expected movement
    assert j.sample(6.5, 490, True) < -5        # jumped back
    assert j.sample(7.5, 900, False) == 0       # paused: nothing to say


def test_jump_catcher_skip_silence_slack():
    j = JumpLogic()
    j.sample(0, 0, True)
    assert j.sample(1, 9, True, slack=20) == 0


# ----------------------------------------------------------------- themes
def test_themes_match_android_set():
    assert [p.id for p in themes.PALETTES] == ["lectern", "mono", "paper", "arch", "terminal", "forest",
                                               "nord", "ember", "rose", "ink"]
    assert themes.by_id("system") is None
    css = themes.css_for(themes.by_id("arch"))
    assert "--accent-bg-color: #1793D1;" in css and "@define-color accent_bg_color #1793D1;" in css
