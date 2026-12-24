"""What differs between Linux and Windows about folders and paths. No gi imports here."""
import os
import sys
from pathlib import Path

IS_WINDOWS = sys.platform == "win32"

# folders Windows keeps on every drive; they show up when a whole drive is the library
_SYSTEM_DIRS = {"$recycle.bin", "system volume information"}


def base_dirs(slug, env=None, windows=IS_WINDOWS, home=None):
    """(data, cache, state) folders. XDG variables win on both systems, so tests can use a sandbox."""
    env = os.environ if env is None else env
    home = Path.home() if home is None else Path(home)
    if windows:
        base = Path(env.get("LOCALAPPDATA") or home / "AppData" / "Local") / "Lectern"
        fallback = (base, base / "cache", base / "logs")
    else:
        fallback = (home / ".local/share" / slug, home / ".cache" / slug, home / ".local/state" / slug)
    names = ("XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME")
    return tuple(Path(env[n]) / slug if env.get(n) else d for n, d in zip(names, fallback))


def inside(path, root):
    """True if ``path`` lies somewhere below the folder ``root``."""
    ends = "/\\" if IS_WINDOWS else "/"
    return path.startswith(root.rstrip(ends) + os.sep)


def skip_dir(name):
    """Folders a library scan never looks into."""
    return name.startswith(".") or (IS_WINDOWS and name.casefold() in _SYSTEM_DIRS)


def display(path):
    """A path as people write it: ~/Audiobooks on Linux, the full path on Windows."""
    path = str(path)
    return path if IS_WINDOWS else path.replace(str(Path.home()), "~", 1)
