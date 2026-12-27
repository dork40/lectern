"""The next file of a folder book has to follow the one before without a pause."""
import math
import struct
import wave

import pytest

pytest.importorskip("gi")
import gi  # noqa: E402

gi.require_version("Gst", "1.0")
from gi.repository import GLib, Gst  # noqa: E402

from lectern.audiofx import EffectsChain, EffectSettings  # noqa: E402

Gst.init(None)
RATE = 22050


def tone(path, seconds):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(i / 8))) for i in range(int(RATE * seconds))))
    return Gst.filename_to_uri(str(path))


def render(uris, fx, seek=None):
    """Play the files through the chain as fast as possible: [(start, end)] of every buffer in
    running time, which is when a sound card would play it."""
    playbin = Gst.ElementFactory.make("playbin")
    playbin.set_property("flags", 0x2 | 0x10)
    sink = Gst.ElementFactory.make("fakesink")
    playbin.set_property("audio-sink", sink)
    playbin.set_property("audio-filter", fx.bin)
    queue, out, segment, loop = list(uris[1:]), [], [None], GLib.MainLoop()

    def probe(_pad, info):
        if info.type & Gst.PadProbeType.BUFFER:
            b = info.get_buffer()
            start = segment[0].to_running_time(Gst.Format.TIME, b.pts)
            out.append((start / Gst.SECOND, (start + b.duration) / Gst.SECOND))
        elif info.get_event().type == Gst.EventType.SEGMENT:
            segment[0] = info.get_event().parse_segment().copy()
        elif info.get_event().type == Gst.EventType.FLUSH_STOP:
            out.clear()
        return Gst.PadProbeReturn.OK

    def message(_bus, m):
        if m.type == Gst.MessageType.ASYNC_DONE:
            if message.seek is not None:
                at, message.seek = message.seek, None
                playbin.seek_simple(Gst.Format.TIME, Gst.SeekFlags.FLUSH | Gst.SeekFlags.ACCURATE, int(at * Gst.SECOND))
            else:
                playbin.set_state(Gst.State.PLAYING)
        elif m.type in (Gst.MessageType.EOS, Gst.MessageType.ERROR):
            message.ended = m.type
            loop.quit()

    message.seek, message.ended = seek, None
    sink.get_static_pad("sink").add_probe(Gst.PadProbeType.BUFFER | Gst.PadProbeType.EVENT_BOTH
                                          | Gst.PadProbeType.EVENT_FLUSH, probe)
    playbin.connect("about-to-finish", lambda p: queue and p.set_property("uri", queue.pop(0)))
    bus = playbin.get_bus()
    bus.add_signal_watch()
    bus.connect("message", message)
    playbin.set_property("uri", uris[0])
    playbin.set_state(Gst.State.PAUSED)
    guard = GLib.timeout_add_seconds(20, loop.quit)
    loop.run()
    playbin.set_state(Gst.State.NULL)
    bus.remove_signal_watch()
    assert message.ended == Gst.MessageType.EOS
    GLib.source_remove(guard)
    return out


def longest_gap(buffers):
    return max(b[0] - a[1] for a, b in zip(buffers, buffers[1:]))


@pytest.mark.parametrize("semitones", [0.0, 3.0])
@pytest.mark.parametrize("seek", [None, 1.5])
def test_no_pause_between_files(tmp_path, semitones, seek):
    fx = EffectsChain()
    if fx.shifter is None:
        pytest.skip("needs the pitch element (gst-plugins-bad)")
    fx.apply(EffectSettings(pitch=semitones))
    lengths = (3.0, 2.0, 4.0)
    out = render([tone(tmp_path / f"{i}.wav", s) for i, s in enumerate(lengths)], fx, seek)
    assert longest_gap(out) < 0.05
    assert out[-1][1] == pytest.approx(sum(lengths) - (seek or 0), abs=0.15)
    # nothing swallowed at the joins either
    assert sum(b - a for a, b in out) == pytest.approx(sum(lengths) - (seek or 0), abs=0.15)
