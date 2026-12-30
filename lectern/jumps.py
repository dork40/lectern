"""Jump catcher: notices when the book moves on its own, logs it, and offers Undo.

Mirrors Lectern for Android. Every second while playing, the position should have moved by
about (elapsed wall time x speed). A jump of more than ``THRESHOLD`` seconds that Lectern
didn't ask for (no seek in the last moment) is written to ``jumps.log`` in the state folder,
and a forward jump is offered back with Undo.
"""
import logging
import time

from .const import STATE_DIR

log = logging.getLogger(__name__)

THRESHOLD = 5.0          # seconds of unexplained movement
OWN_SEEK_GRACE = 1.5     # a seek Lectern made this recently explains any jump
LOG_PATH = STATE_DIR / "jumps.log"
LOG_MAX_BYTES = 200_000


class JumpLogic:
    """Pure decision part, fed (now, position, playing, rate)."""

    def __init__(self):
        self.prev = None          # (time, position) of the last sample while playing
        self.last_seek = -1e9

    def seeked(self, now):
        self.last_seek = now
        self.prev = None

    def reset(self):
        self.prev = None

    def sample(self, now, position, playing, rate=1.0, slack=0.0):
        """Returns the unexplained jump in seconds (positive = ahead), or 0."""
        if not playing:
            self.prev = None
            return 0.0
        prev, self.prev = self.prev, (now, position)
        if prev is None or now - self.last_seek < OWN_SEEK_GRACE:
            return 0.0
        dt = now - prev[0]
        if dt <= 0 or dt > 10:     # suspended / stalled main loop: can't tell
            return 0.0
        jump = position - prev[1] - dt * rate
        if jump > THRESHOLD + slack or jump < -THRESHOLD:
            return jump
        return 0.0


def write_log(line):
    try:
        LOG_PATH.parent.mkdir(parents=True, exist_ok=True)
        if LOG_PATH.exists() and LOG_PATH.stat().st_size > LOG_MAX_BYTES:
            keep = LOG_PATH.read_text(encoding="utf-8", errors="replace")[-LOG_MAX_BYTES // 2:]
            LOG_PATH.write_text(keep, encoding="utf-8")
        with LOG_PATH.open("a", encoding="utf-8") as f:
            f.write(f"{time.strftime('%Y-%m-%dT%H:%M:%S')} {line}\n")
    except OSError as e:
        log.debug("jump log: %s", e)
