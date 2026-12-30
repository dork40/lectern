"""Use the finished Windows program like a person: keyboard, mouse, a second start, closing it.

Usage: drive.py <folder with Lectern-*.zip and testlib.zip> <folder for screenshots>
Runs with any Python on Windows; nothing of Lectern is imported. What happened is read from the
program's own database and from Windows (window list, media session, power requests).
"""
import ctypes
import glob
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
import zipfile
from ctypes import wintypes as wt
from pathlib import Path

from PIL import ImageGrab

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]

artifacts, shots = Path(sys.argv[1]), Path(sys.argv[2])
shots.mkdir(parents=True, exist_ok=True)
HOME = Path("C:/Lectern test/Zoë Nowak")
PROGRAM = Path("C:/Lectern test/Programs für mich/Lectern/Lectern.exe")
DATA = HOME / "AppData" / "Local" / "Lectern"
BOOKS = HOME / "Audiobooks"
results = []


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(f"{'ok  ' if ok else 'FAIL'} {name}{'  ' + str(detail) if detail != '' else ''}", flush=True)
    return ok


def wait(fn, seconds=15, step=0.25):
    end = time.monotonic() + seconds
    while True:
        value = fn()
        if value or time.monotonic() > end:
            return value
        time.sleep(step)


# ------------------------------------------------------------------ program
def clean_env():
    root = os.environ["SystemRoot"]
    env = {k: os.environ[k] for k in ("SystemRoot", "SystemDrive", "windir", "ComSpec", "NUMBER_OF_PROCESSORS",
                                      "PROCESSOR_ARCHITECTURE", "OS") if k in os.environ}
    env.update(PATH=f"{root}\\System32;{root}", USERPROFILE=str(HOME), LOCALAPPDATA=str(HOME / "AppData/Local"),
               APPDATA=str(HOME / "AppData/Roaming"), TEMP=str(HOME / "Temp"), TMP=str(HOME / "Temp"),
               LECTERN_AUDIO_SINK="fakesink sync=true async=true", G_MESSAGES_PREFIXED="")
    return env


def start(*args):
    err = open(shots / "stderr.txt", "ab")
    return subprocess.Popen([str(PROGRAM), *map(str, args)], env=clean_env(), cwd=HOME, stderr=err, stdout=err)


def windows(pid, visible=True):
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(wt.HWND(hwnd), ctypes.byref(owner))
        title = ctypes.create_unicode_buffer(200)
        user32.GetWindowTextW(wt.HWND(hwnd), title, 200)
        if owner.value == pid and title.value == "Lectern" and bool(user32.IsWindowVisible(wt.HWND(hwnd))) == visible:
            found.append(hwnd)
        return True
    user32.EnumWindows(each, 0)
    return found


def rect(hwnd):
    r, origin = wt.RECT(), wt.POINT(0, 0)
    user32.GetClientRect(wt.HWND(hwnd), ctypes.byref(r))
    user32.ClientToScreen(wt.HWND(hwnd), ctypes.byref(origin))
    return origin.x, origin.y, r.right, r.bottom


def shot(name, hwnd=None, whole=False):
    time.sleep(0.8)
    img = ImageGrab.grab(all_screens=False)
    if hwnd and not whole:
        x, y, w, h = rect(hwnd)
        img = img.crop((x, y, x + w, y + h))
    img.save(shots / f"{name}.png")


def click(hwnd, x, y):
    """x from the middle of the window, y from its top (negative: from the bottom)."""
    ox, oy, w, h = rect(hwnd)
    user32.SetCursorPos(ox + w // 2 + x, oy + (y if y >= 0 else h + y))
    time.sleep(0.15)
    user32.mouse_event(2, 0, 0, 0, 0)
    time.sleep(0.06)
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.5)


CTRL, RIGHT, SPACE, ESC = 0x11, 0x27, 0x20, 0x1B


def key(vk, *mods):
    for m in mods:
        user32.keybd_event(m, 0, 0, 0)
    ext = 1 if vk == RIGHT else 0
    user32.keybd_event(vk, user32.MapVirtualKeyW(vk, 0), ext, 0)
    time.sleep(0.05)
    user32.keybd_event(vk, user32.MapVirtualKeyW(vk, 0), ext | 2, 0)
    for m in mods:
        user32.keybd_event(m, 0, 2, 0)
    time.sleep(0.4)


def sql(query, *args):
    con = sqlite3.connect(f"file:{(DATA / 'library.db').as_posix()}?mode=ro", uri=True, timeout=5)
    try:
        return con.execute(query, args).fetchall()
    finally:
        con.close()


def setting(name):
    rows = sql("SELECT value FROM settings WHERE key=?", name)
    return json.loads(rows[0][0]) if rows else None


def position(title):
    rows = sql("SELECT p.position FROM progress p JOIN books b ON b.id=p.book_id WHERE b.title=?", title)
    return rows[0][0] if rows else 0.0


def powershell(script):
    r = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=90)
    return (r.stdout + r.stderr).strip()


MEDIA = r"""
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$as = ([System.WindowsRuntimeSystemExtensions].GetMethods() | ? { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, $type) { $t = $as.MakeGenericMethod($type).Invoke($null, @($op)); $null = $t.Wait(8000); $t.Result }
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType=WindowsRuntime]
$m = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
foreach ($s in $m.GetSessions()) {
  $p = Await ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
  "$($s.SourceAppUserModelId)|$($s.GetPlaybackInfo().PlaybackStatus)|$($p.Title)|$($p.Artist)|$($p.AlbumTitle)|cover=$($p.Thumbnail -ne $null)"
  ACTION
}
"""


def media_session(action=""):
    return powershell(MEDIA.replace("ACTION", action))


def quit_and_wait(p, seconds=15):
    key(ord("Q"), CTRL)
    try:
        return p.wait(seconds)
    except subprocess.TimeoutExpired:
        return None


def big_screen():
    powershell("Set-DisplayResolution -Width 1920 -Height 1080 -Force")
    time.sleep(2)


# ----------------------------------------------------------------- the story
def main():
    big_screen()
    shutil.rmtree("C:/Lectern test", ignore_errors=True)
    for d in (HOME / "Temp", HOME / "AppData/Local", HOME / "AppData/Roaming", PROGRAM.parents[1]):
        d.mkdir(parents=True)
    with zipfile.ZipFile(glob.glob(str(artifacts / "Lectern-*.zip"))[0]) as z:
        z.extractall(PROGRAM.parents[1])
    with zipfile.ZipFile(artifacts / "testlib.zip") as z:
        z.extractall(BOOKS)
    files = sorted(str(p.relative_to(BOOKS)) for p in BOOKS.rglob("*") if p.is_file())
    print("library:", *files, sep="\n  ")

    t = time.monotonic()
    app = start()
    win = wait(lambda: windows(app.pid), 60)
    if not check("window opens", win, f"{time.monotonic() - t:.1f} s"):
        shot("0-nothing")
        return
    win = win[0]
    user32.SetForegroundWindow(wt.HWND(win))
    time.sleep(2)
    shot("1-first-start", win)
    shot("1-first-start-desktop", whole=True)
    check("data is below %LOCALAPPDATA%", (DATA / "library.db").is_file() and (DATA / "logs/lectern.log").is_file())
    check("Ctrl+Q ends it", quit_and_wait(app) == 0, app.poll())

    con = sqlite3.connect(DATA / "library.db")
    for k, v in {"cover_auto_fetch": False, "sleep_fade_seconds": 5, "sleep_rewind_seconds": 5,
                 "sleep_last": {"mode": "duration", "seconds": 8}}.items():
        con.execute("INSERT OR REPLACE INTO settings VALUES(?, ?)", (k, json.dumps(v)))
    con.commit()
    con.close()

    t = time.monotonic()
    app = start()
    win = wait(lambda: windows(app.pid), 60, 0.05)[0]
    print(f"     second start: window after {time.monotonic() - t:.1f} s")
    user32.SetForegroundWindow(wt.HWND(win))
    time.sleep(1.5)
    click(win, 0, int(os.environ.get("USE_BUTTON_Y", "531")))
    books = wait(lambda: len(sql("SELECT 1 FROM books")) >= 7 and sql("SELECT title, author, kind, duration, chapters, cover_path FROM books"), 30)
    for b in books or sql("SELECT title, author, kind, duration, chapters, cover_path FROM books"):
        print("  ", b[0], "|", b[1], "|", b[2], f"| {b[3]:.0f} s |", len(json.loads(b[4])), "chapters | cover", bool(b[5]))
    titles = {b[0]: b for b in books or []}
    check("library scanned", len(titles) == 7, len(titles))
    check("m4b chapters", "The Quiet Orbit" in titles and len(json.loads(titles["The Quiet Orbit"][4])) == 3)
    check("mp3 chapters", "Short Stories at Night" in titles and len(json.loads(titles["Short Stories at Night"][4])) == 2)
    check("names with ß, ł, 夜 and Cyrillic", "Straße nach Süden" in titles and "Тихий берег" in titles, list(titles))
    shot("2-library", win)

    # a book from Explorer, while Lectern runs
    book = next(BOOKS.rglob("Straße nach Süden*.m4b"))
    second = start(book)
    check("second start ends by itself", wait(lambda: second.poll() is not None, 20), second.poll())
    playing = wait(lambda: position("Straße nach Süden") > 1, 15)
    check("it plays the file it was given", playing, position("Straße nach Süden"))
    check("still one window", len(windows(app.pid)) == 1)
    check("and comes to the front", wait(lambda: user32.GetForegroundWindow() == win, 3))
    shot("3-now-playing", win)

    # the book with chapters: seek, bookmark, speed
    second = start(BOOKS / "Mara Ellison/The Quiet Orbit.m4b")
    wait(lambda: position("The Quiet Orbit") > 1, 15)
    a, t = position("The Quiet Orbit"), time.monotonic()
    time.sleep(7)
    b, dt = position("The Quiet Orbit"), time.monotonic() - t
    check("position moves at normal speed", abs((b - a) - dt) < 4, f"{b - a:.1f} s in {dt:.1f} s")
    session = media_session()
    print("media session:", session)
    check("Windows shows title and state", "Playing" in session and "The Quiet Orbit" in session and "Mara Ellison" in session)
    check("with the cover", "cover=True" in session)
    requests = powershell("powercfg /requests")
    check("computer stays awake while playing", "Lectern.exe" in requests, "" if "Lectern.exe" in requests else requests)
    user32.SetForegroundWindow(wt.HWND(win))
    time.sleep(1)
    b = position("The Quiet Orbit")
    key(0x09)           # Tab: on the slider the arrow keys move the slider
    key(RIGHT)
    check("arrow key seeks 60 s", wait(lambda: position("The Quiet Orbit") > b + 50, 8), position("The Quiet Orbit"))
    key(ord("D"), CTRL)
    marks = wait(lambda: sql("SELECT position FROM bookmarks"), 5)
    check("bookmark", marks and marks[0][0] > 60, marks)
    shot("4-bookmark", win)
    time.sleep(9)      # the messages about new books and the bookmark cover the buttons
    click(win, -84, 741)
    shot("5-speed-menu", win)
    click(win, *json.loads(os.environ.get("SPEED_2X", "[0, 600]")))
    rate = wait(lambda: sql("SELECT rate FROM books WHERE title='The Quiet Orbit'")[0][0], 5)
    check("speed changed in the menu", rate and rate != 1.0, rate)
    shot("6-speed-set", win)
    key(ESC)
    a, t = position("The Quiet Orbit"), time.monotonic()
    time.sleep(9)
    b, dt = position("The Quiet Orbit"), time.monotonic() - t
    check("and it plays that fast", rate and abs((b - a) / dt - rate) < 0.6, f"{(b - a) / dt:.2f}x")

    # maximised and restored the way the taskbar menu does it
    normal = rect(win)
    user32.PostMessageW(wt.HWND(win), 0x112, 0xF030, 0)
    time.sleep(1.5)
    full = rect(win)
    click(win, -84, -107)
    shot("6-maximised", win)
    check("maximised window keeps its size when a menu opens", full[2] == 1920 and rect(win) == full, (full, rect(win)))
    key(ESC)
    user32.PostMessageW(wt.HWND(win), 0x112, 0xF120, 0)
    time.sleep(1.5)
    check("and goes back", rect(win) == normal, (normal, rect(win)))

    # sleep timer: 8 seconds, from the dialog
    media_session("$null = Await ($s.TryPauseAsync()) ([bool])")
    time.sleep(1)
    a = position("The Quiet Orbit")
    time.sleep(4)
    check("pause from Windows' media controls", position("The Quiet Orbit") == a and "Paused" in media_session())
    check("computer may sleep when paused", "Lectern.exe" not in powershell("powercfg /requests"))
    second = start(BOOKS / "Ines Calloway - Short Stories at Night.mp3")
    wait(lambda: position("Short Stories at Night") > 1, 15)
    user32.SetForegroundWindow(wt.HWND(win))
    time.sleep(0.5)
    key(ord("T"), CTRL)
    shot("7-sleep-timer", win)
    click(win, *json.loads(os.environ.get("START_TIMER", "[0, 560]")))
    time.sleep(1)
    shot("8-timer-running", win)
    stopped = wait(lambda: "Paused" in media_session(), 40, 1)
    a = position("Short Stories at Night")
    time.sleep(4)
    check("sleep timer stops the book", stopped and position("Short Stories at Night") == a, a)
    shot("9-timer-ended", win)

    # library changes on disk
    (BOOKS / "Jonah Pike").rename(BOOKS / "Jonah Pike (moved)")
    shutil.copy(BOOKS / "Penny Arden - Small Hours.flac", BOOKS / "Ana Müller - Neu.flac")
    check("a new file appears by itself", wait(lambda: sql("SELECT 1 FROM books WHERE path LIKE '%Neu.flac'"), 20))
    check("a renamed folder is followed", wait(lambda: sql("SELECT 1 FROM books WHERE path LIKE '%(moved)%'"), 10))

    # closed while playing: goes on in the notification area
    key(SPACE)
    wait(lambda: "Playing" in media_session(), 10, 1)
    user32.PostMessageW(wt.HWND(win), 0x10, 0, 0)
    time.sleep(2)
    a = position("Short Stories at Night")
    user32.SetForegroundWindow(user32.FindWindowW("Shell_TrayWnd", None))
    key(ord("B"), 0x5B)         # Win+B, Enter: the icons behind the little arrow
    key(0x0D)
    shot("10-closed-desktop", whole=True)
    key(ESC)
    time.sleep(5)
    check("goes on playing with the window closed",
          app.poll() is None and not windows(app.pid) and position("Short Stories at Night") > a)
    second = start()
    check("starting it again brings the window back", wait(lambda: windows(app.pid), 15))
    time.sleep(1)
    key(SPACE)
    time.sleep(1)
    a = position("Short Stories at Night")
    if app.poll() is None:
        user32.SetForegroundWindow(wt.HWND(win))
        check("quits", quit_and_wait(app) == 0, app.poll())

    app = start()
    win = wait(lambda: windows(app.pid), 60)[0]
    time.sleep(2)
    b = position("Short Stories at Night")
    check("position kept after a restart", a > 1 and abs(a - b) < 1.5, f"{a:.1f} -> {b:.1f}")
    user32.SetForegroundWindow(wt.HWND(win))
    shot("11-reopened", win)
    key(0xBC, CTRL)
    shot("12-preferences", win)
    key(ESC)
    # paused, so closing the window ends the program instead of moving it to the notification area
    subprocess.run(["taskkill", "/PID", str(app.pid)], capture_output=True)
    check("closing the window while paused ends it", wait(lambda: app.poll() is not None, 10), app.poll())


try:
    main()
except Exception:
    import traceback
    traceback.print_exc()
    results.append(("test ran to its end", False))
    shot("99-stopped-here", whole=True)
finally:
    subprocess.run(["taskkill", "/F", "/IM", "Lectern.exe"], capture_output=True)
    if (DATA / "logs").is_dir():
        shutil.copytree(DATA / "logs", shots / "logs", dirs_exist_ok=True)
    for f in (shots / "stderr.txt", DATA / "logs/lectern.log"):
        if f.is_file():
            print(f"---- {f.name}\n" + f.read_text("utf-8", "replace")[-6000:])
bad = [n for n, ok in results if not ok]
print(f"\n{len(results) - len(bad)} of {len(results)} ok", *(f"FAIL {n}" for n in bad), sep="\n")
sys.exit(1 if bad else 0)
