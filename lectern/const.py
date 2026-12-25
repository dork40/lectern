from .paths import base_dirs

APP_ID = "io.github.dork40.Lectern"
APP_NAME = "Lectern"
APP_SLUG = "lectern"
VERSION = "0.10.0"
# bump when scanning/metadata rules change: existing libraries get one full rescan
SCAN_VERSION = 4

DATA_DIR, CACHE_DIR, STATE_DIR = base_dirs(APP_SLUG)
COVER_CACHE = CACHE_DIR / "covers"
THUMB_CACHE = CACHE_DIR / "thumbs"
DB_PATH = DATA_DIR / "library.db"

AUDIO_EXTS = {".m4b", ".m4a", ".mp3", ".ogg", ".oga", ".opus", ".flac"}
IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp"}
COVER_NAMES = ("cover", "folder", "front", "album", "art", "poster")

USER_AGENT = f"{APP_NAME}/{VERSION} (audiobook player; +https://github.com/dork40/lectern)"


def ensure_dirs():
    for d in (DATA_DIR, CACHE_DIR, STATE_DIR, COVER_CACHE, THUMB_CACHE):
        d.mkdir(parents=True, exist_ok=True)
