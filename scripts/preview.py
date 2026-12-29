#!/usr/bin/env python3
"""Try the Rust version beside the installed Lectern.

    scripts/preview.py start      build the newest state, copy your library data, then open "Lectern Preview"
    scripts/preview.py remove     quit it and delete the copy again

It is a program of its own: other name, other application ID, other folders. Your library data is only read, once, for the
copy; places, bookmarks and settings changed in the preview stay in the preview. The preview reads your audio files,
but is built without the ability to change them.
"""
import filecmp
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
PROGRAM = HERE / "target/preview/lectern-preview"
MARK = "made-by-preview.txt"
BUS = "org.mpris.MediaPlayer2.lectern-preview"


def folders(name):
    """Data, cache and state folder of the app called so."""
    home = Path.home()
    places = (("XDG_DATA_HOME", ".local/share"), ("XDG_CACHE_HOME", ".cache"), ("XDG_STATE_HOME", ".local/state"))
    return [Path(os.environ.get(var) or home / default) / name for var, default in places]


def copy_database(old, new):
    """A whole copy, also while Lectern runs. Nothing is written beside the original, not even SQLite's helper files."""
    with tempfile.TemporaryDirectory(dir=new.parent) as tmp:
        try:
            # works only while somebody has it open; otherwise SQLite would make its helper files beside it
            if not all(Path(f"{old}{end}").exists() for end in ("-shm", "-wal")):
                raise sqlite3.OperationalError
            source = sqlite3.connect(f"{old.as_uri()}?mode=ro&readonly_shm=1", uri=True)
            source.execute("SELECT count(*) FROM books").fetchone()
        except sqlite3.OperationalError:
            # nobody has, so the files don't change now
            for end in ("", "-wal"):
                if Path(f"{old}{end}").exists():
                    shutil.copyfile(f"{old}{end}", f"{tmp}/library.db{end}")
            source = sqlite3.connect(f"{tmp}/library.db")
        copy = sqlite3.connect(new)
        source.backup(copy)
        source.close()
        ok = copy.execute("PRAGMA quick_check").fetchone()[0]
        if ok != "ok":
            sys.exit(f"The copy of the library is damaged: {ok}")
        return copy


def copy_data():
    old, new = folders("lectern"), folders("lectern-preview")
    if new[0].exists():
        return False
    for folder in new:
        folder.parent.mkdir(parents=True, exist_ok=True)
    made = Path(tempfile.mkdtemp(prefix=".lectern-preview-", dir=new[0].parent))
    try:
        (made / MARK).write_text("A copy for trying Lectern in Rust. `scripts/preview.py remove` deletes it.\n")
        if (old[0] / "library.db").exists():
            db = copy_database(old[0] / "library.db", made / "library.db")
            if (old[1] / "covers").is_dir():
                shutil.copytree(old[1] / "covers", new[1] / "covers", dirs_exist_ok=True)
            (new[1] / MARK).parent.mkdir(parents=True, exist_ok=True)
            (new[1] / MARK).touch()
            # covers kept by Lectern are looked up in the copy
            was = str(old[1] / "covers") + "/"
            db.execute("UPDATE books SET cover_path = ? || substr(cover_path, ?) WHERE substr(cover_path, 1, ?) = ?",
                       (str(new[1] / "covers") + "/", len(was) + 1, len(was), was))
            db.commit()
            db.close()
        for file, to in ((old[1] / "albums.json", new[1]), (old[0] / "airplay-pairings.json", made)):
            if file.exists():
                shutil.copy2(file, to)
        made.rename(new[0])     # only a complete copy gets the name
    except BaseException:
        shutil.rmtree(made, ignore_errors=True)
        raise
    return True


def build():
    """The newest state of this folder. Quick when nothing has changed since the last time."""
    built = HERE / "target/preview-build/release/lectern"
    if not built.exists():
        print("Building it first, this takes a few minutes …", flush=True)
    if shutil.which("cargo") or not PROGRAM.exists():
        subprocess.run(["nice", "cargo", "build", "--release", "-j4", "-p", "lectern", "--features", "preview", "--target-dir",
                        HERE / "target/preview-build"], cwd=HERE, check=True)
    if built.exists() and not (PROGRAM.exists() and filecmp.cmp(built, PROGRAM, shallow=False)):
        quit_it()       # an old one would only come to the front
        PROGRAM.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(built, f"{PROGRAM}.new")
        os.replace(f"{PROGRAM}.new", PROGRAM)


def running():
    r = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus",
                        "--method", "org.freedesktop.DBus.NameHasOwner", BUS], capture_output=True, text=True)
    return "true" in r.stdout


def start():
    build()
    if copy_data():
        print("Your library data was copied; the original stays as it is.")
    else:
        print("Going on with the copy made before.")
    env = {k: v for k, v in os.environ.items() if not k.startswith("LECTERN_")}
    subprocess.Popen([PROGRAM], env=env, cwd=Path.home(), start_new_session=True, stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print("Lectern Preview is starting.")


def quit_it():
    if running():
        subprocess.run(["gdbus", "call", "--session", "--dest", BUS, "--object-path", "/org/mpris/MediaPlayer2",
                        "--method", "org.mpris.MediaPlayer2.Quit"], stdout=subprocess.DEVNULL)
        end = time.monotonic() + 15
        while running():
            if time.monotonic() > end:
                sys.exit("Lectern Preview doesn't quit. Close it, then try again.")
            time.sleep(0.2)
        time.sleep(1)


def remove():
    quit_it()
    data, cache, state = folders("lectern-preview")
    if data.exists() and not (data / MARK).exists():
        sys.exit(f"{data} wasn't made by this script, so it stays.")
    for folder in (data, cache, state, HERE / "target/preview", HERE / "target/preview-build"):
        shutil.rmtree(folder, ignore_errors=True)
    print("Lectern Preview and its copy are gone. Your Lectern is as it was.")


if __name__ == "__main__":
    if sys.argv[1:] == ["start"]:
        start()
    elif sys.argv[1:] == ["remove"]:
        remove()
    else:
        sys.exit(__doc__)
