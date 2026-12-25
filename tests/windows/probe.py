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
def winup2():
    for vk, ext, up in ((0x5B,1,0),(0x26,1,0),(0x26,1,2),(0x5B,1,2)):
        user32.keybd_event(vk, user32.MapVirtualKeyW(vk, 0) or 0x5B, ext | up, 0); time.sleep(.08)
def sysmax():
    user32.PostMessageW(wt.HWND(win), 0x112, 0xF030, 0)
def dbl():
    ox, oy, w, h = rect(win)
    user32.SetCursorPos(ox + w // 2 - 200, oy + 51); time.sleep(.2)
    for _ in range(2):
        user32.mouse_event(2,0,0,0,0); time.sleep(.03); user32.mouse_event(4,0,0,0,0); time.sleep(.08)
def drag():
    ox, oy, w, h = rect(win); x = ox + w // 2 - 200
    user32.SetCursorPos(x, oy + 51); time.sleep(.2); user32.mouse_event(2,0,0,0,0); time.sleep(.1)
    for y in range(oy + 51, -1, -6):
        user32.SetCursorPos(x, max(y, 0)); time.sleep(.015)
    time.sleep(.5); user32.mouse_event(4,0,0,0,0)
for label, how in (("winup", winup2), ("sysmax", sysmax), ("doubleclick", dbl), ("dragtop", drag)):
    app = start(BOOKS / "Mara Ellison/The Quiet Orbit.m4b")
    win = wait(lambda: windows(app.pid), 60, 0.05)[0]
    time.sleep(4)
    go(label, how)
    subprocess.run(["taskkill", "/F", "/PID", str(app.pid)], capture_output=True); app.wait(20)
    shutil.rmtree(DATA, ignore_errors=True)
