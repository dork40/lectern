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

for i in range(26):
    shutil.rmtree(DATA, ignore_errors=True)
    log = []
    app = start()
    win = wait(lambda: windows(app.pid), 60, 0.05)[0]
    log.append(("shown", state(win)))
    user32.SetForegroundWindow(wt.HWND(win))
    for _ in range(15):
        time.sleep(0.1)
        if state(win) != log[-1][1]: log.append(("wait", state(win)))
    ox, oy, w, h = rect(win)
    user32.SetCursorPos(ox + w // 2, oy + 531); time.sleep(0.15)
    if state(win) != log[-1][1]: log.append(("moved", state(win)))
    user32.mouse_event(2, 0, 0, 0, 0); time.sleep(0.06)
    if state(win) != log[-1][1]: log.append(("down", state(win)))
    user32.mouse_event(4, 0, 0, 0, 0)
    for _ in range(30):
        time.sleep(0.1)
        if state(win) != log[-1][1]: log.append(("after", state(win)))
    n = len(sql("SELECT 1 FROM books"))
    print(i, n, *log, flush=True)
    if user32.IsZoomed(wt.HWND(win)) or not n:
        shot(f"bad{i}", whole=True)
    subprocess.run(["taskkill", "/PID", str(app.pid)], capture_output=True)
    app.wait(20)
