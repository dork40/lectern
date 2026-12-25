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
for i in range(24):
    fg = i % 3        # 0: leave alone, 1: to the front at once, 2: to the front after 1.5 s
    app = start()
    t0 = time.monotonic()
    win = wait(lambda: windows(app.pid), 60, 0.02)[0]
    seen, front, t1 = [], False, time.monotonic()
    while time.monotonic() - t1 < 4:
        el = time.monotonic() - t1
        if not front and (fg == 1 or fg == 2 and el > 1.5):
            user32.SetForegroundWindow(wt.HWND(win)); front = True
        s = (*rect(win), "MAX" if user32.IsZoomed(wt.HWND(win)) else "")
        if not seen or seen[-1][1] != s:
            seen.append((round(el, 2), s))
        time.sleep(0.02)
    print(i, "front" + str(fg), f"start {t1 - t0:.1f}", *seen, flush=True)
    if user32.IsZoomed(wt.HWND(win)):
        shot(f"max{i}", whole=True)
    subprocess.run(["taskkill", "/PID", str(app.pid)], capture_output=True)
    app.wait(20)
