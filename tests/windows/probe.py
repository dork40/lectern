"""Does the window ever open maximised by itself?"""
import sys
sys.argv = sys.argv[:3]
src = open("tests/windows/drive.py", encoding="utf-8").read().split("\ntry:\n    main()")[0]
exec(compile(src, "drive.py", "exec"))
big_screen()
import glob
for d in (HOME / "Temp", HOME / "AppData/Local", HOME / "AppData/Roaming", PROGRAM.parents[1]):
    d.mkdir(parents=True, exist_ok=True)
with zipfile.ZipFile(glob.glob(str(artifacts / "Lectern-*.zip"))[0]) as z:
    z.extractall(PROGRAM.parents[1])
BOOKS.mkdir()
with zipfile.ZipFile(artifacts / "testlib.zip") as z:
    z.extractall(BOOKS)

def state(win):
    fg = user32.GetForegroundWindow()
    return (*rect(win), "MAX" if user32.IsZoomed(wt.HWND(win)) else "", "fg" if fg == win else f"other:{fg}")

DATA.mkdir(parents=True, exist_ok=True)
con = None
def go(label, maximise):
    user32.SetForegroundWindow(wt.HWND(win)); time.sleep(.5)
    maximise(); time.sleep(1.5)
    print(label, "maximised:", state(win), flush=True); shot(label + "-1", whole=True)
    ox, oy, w, h = rect(win)
    click(win, -84, SPEED(h)); time.sleep(.7)
    print(label, "speed clicked:", state(win), flush=True); shot(label + "-2", whole=True)
    key(ESC); time.sleep(.5)
    print(label, "after esc:", state(win), flush=True)
    key(ord("T"), CTRL); time.sleep(1); shot(label + "-3", whole=True)
    print(label, "dialog:", state(win), flush=True)
    key(ESC); time.sleep(.5)
def SPEED(h): return h - 107
def winup():
    user32.keybd_event(0x5B,0,0,0); user32.keybd_event(0x26,user32.MapVirtualKeyW(0x26,0),1,0); time.sleep(.05)
    user32.keybd_event(0x26,user32.MapVirtualKeyW(0x26,0),3,0); user32.keybd_event(0x5B,0,2,0)
def button():
    ox, oy, w, h = rect(win); click(win, w // 2 - 85, 51)
def restore():
    user32.ShowWindow(wt.HWND(win), 9); time.sleep(1)
for label, how in (("button", button), ("winup", winup), ("showwindow", lambda: user32.ShowWindow(wt.HWND(win), 3))):
    shutil.rmtree(DATA, ignore_errors=True)
    app = start(BOOKS / "Mara Ellison/The Quiet Orbit.m4b")
    win = wait(lambda: windows(app.pid), 60, 0.05)[0]
    time.sleep(4)
    go(label, how)
    subprocess.run(["taskkill", "/F", "/PID", str(app.pid)], capture_output=True); app.wait(20)
