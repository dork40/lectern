"""Starting Lectern on Windows: environment, one instance per library."""
import os
import sys

from ..const import CACHE_DIR, ensure_dirs
from .shell import SingleInstance


def prepare_environment(env=os.environ):
    # Nothing here needs D-Bus; without this GLib starts a message bus of its own in the background.
    env.setdefault("DBUS_SESSION_BUS_ADDRESS", "disabled:")
    # GStreamer's plugin list: never into the program folder, which may be read-only.
    if getattr(sys, "frozen", False):
        env["GST_REGISTRY"] = str(CACHE_DIR / "gstreamer.bin")


def run(application):
    prepare_environment()
    ensure_dirs()
    instance = None
    if not os.environ.get("LECTERN_NON_UNIQUE") and not os.environ.get("LECTERN_SCREENSHOT"):
        instance = SingleInstance()
        if not instance.start_or_hand_over(sys.argv[1:]):
            return 0
    try:
        return application().run(sys.argv)
    finally:
        if instance:
            instance.release()
