"""One hidden window that gives Lectern its place on a Windows desktop.

* a second start hands its files to the running Lectern and ends (Linux: D-Bus activation)
* an icon in the notification area while a book plays with the window closed
* logging off and shutting down save the position first (Linux: SIGTERM)
* owner of the media controls (see media.py)

GLib's main loop dispatches the messages of every window of its thread, so nothing runs extra.
"""
import ctypes
import hashlib
import json
import logging
import os
import sys
import time
from ctypes import wintypes as wt

from ..const import APP_NAME, DATA_DIR

log = logging.getLogger(__name__)

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
shell32 = ctypes.WinDLL("shell32", use_last_error=True)

LRESULT = ctypes.c_ssize_t
WNDPROC = ctypes.WINFUNCTYPE(LRESULT, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)

WM_CLOSE, WM_QUERYENDSESSION, WM_ENDSESSION, WM_COPYDATA = 0x10, 0x11, 0x16, 0x4A
WM_LBUTTONUP, WM_RBUTTONUP, NIN_BALLOONUSERCLICK = 0x202, 0x205, 0x405
WM_TRAY = 0x8000 + 1
NIM_ADD, NIM_MODIFY, NIM_DELETE = 0, 1, 2
NIF_MESSAGE, NIF_ICON, NIF_TIP, NIF_INFO = 1, 2, 4, 0x10
COPYDATA_OPEN = 0x4C454354      # "LECT"
CLASS_NAME = "LecternShell"


class WNDCLASSW(ctypes.Structure):
    _fields_ = [("style", wt.UINT), ("lpfnWndProc", WNDPROC), ("cbClsExtra", ctypes.c_int),
                ("cbWndExtra", ctypes.c_int), ("hInstance", wt.HINSTANCE), ("hIcon", wt.HICON),
                ("hCursor", wt.HANDLE), ("hbrBackground", wt.HBRUSH), ("lpszMenuName", wt.LPCWSTR),
                ("lpszClassName", wt.LPCWSTR)]


class COPYDATASTRUCT(ctypes.Structure):
    _fields_ = [("dwData", ctypes.c_size_t), ("cbData", wt.DWORD), ("lpData", ctypes.c_void_p)]


class NOTIFYICONDATAW(ctypes.Structure):
    _fields_ = [("cbSize", wt.DWORD), ("hWnd", wt.HWND), ("uID", wt.UINT), ("uFlags", wt.UINT),
                ("uCallbackMessage", wt.UINT), ("hIcon", wt.HICON), ("szTip", wt.WCHAR * 128),
                ("dwState", wt.DWORD), ("dwStateMask", wt.DWORD), ("szInfo", wt.WCHAR * 256),
                ("uVersion", wt.UINT), ("szInfoTitle", wt.WCHAR * 64), ("dwInfoFlags", wt.DWORD),
                ("guidItem", ctypes.c_byte * 16), ("hBalloonIcon", wt.HICON)]


class FLASHWINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("hwnd", wt.HWND), ("dwFlags", wt.DWORD), ("uCount", wt.UINT),
                ("dwTimeout", wt.DWORD)]


def _proto(fn, res, *args):
    fn.restype, fn.argtypes = res, args


_proto(user32.DefWindowProcW, LRESULT, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)
_proto(user32.RegisterClassW, wt.ATOM, ctypes.POINTER(WNDCLASSW))
_proto(user32.CreateWindowExW, wt.HWND, wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD, ctypes.c_int, ctypes.c_int,
       ctypes.c_int, ctypes.c_int, wt.HWND, wt.HMENU, wt.HINSTANCE, wt.LPVOID)
_proto(user32.DestroyWindow, wt.BOOL, wt.HWND)
_proto(user32.FindWindowW, wt.HWND, wt.LPCWSTR, wt.LPCWSTR)
_proto(user32.GetWindowThreadProcessId, wt.DWORD, wt.HWND, ctypes.POINTER(wt.DWORD))
_proto(user32.AllowSetForegroundWindow, wt.BOOL, wt.DWORD)
_proto(user32.SetForegroundWindow, wt.BOOL, wt.HWND)
_proto(user32.SendMessageTimeoutW, LRESULT, wt.HWND, wt.UINT, wt.WPARAM, ctypes.c_void_p, wt.UINT, wt.UINT,
       ctypes.POINTER(ctypes.c_size_t))
_proto(user32.RegisterWindowMessageW, wt.UINT, wt.LPCWSTR)
_proto(user32.LoadIconW, wt.HICON, wt.HINSTANCE, ctypes.c_void_p)
_proto(user32.CreatePopupMenu, wt.HMENU)
_proto(user32.AppendMenuW, wt.BOOL, wt.HMENU, wt.UINT, ctypes.c_size_t, wt.LPCWSTR)
_proto(user32.DestroyMenu, wt.BOOL, wt.HMENU)
_proto(user32.TrackPopupMenu, wt.BOOL, wt.HMENU, wt.UINT, ctypes.c_int, ctypes.c_int, ctypes.c_int, wt.HWND,
       wt.LPVOID)
_proto(user32.GetForegroundWindow, wt.HWND)
_proto(user32.FlashWindowEx, wt.BOOL, ctypes.POINTER(FLASHWINFO))
_proto(user32.GetCursorPos, wt.BOOL, ctypes.POINTER(wt.POINT))
_proto(user32.PostMessageW, wt.BOOL, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)
_proto(kernel32.GetModuleHandleW, wt.HMODULE, wt.LPCWSTR)
_proto(kernel32.CreateMutexW, wt.HANDLE, wt.LPVOID, wt.BOOL, wt.LPCWSTR)
_proto(kernel32.WaitForSingleObject, wt.DWORD, wt.HANDLE, wt.DWORD)
_proto(kernel32.ReleaseMutex, wt.BOOL, wt.HANDLE)
_proto(kernel32.CloseHandle, wt.BOOL, wt.HANDLE)
_proto(shell32.ExtractIconW, wt.HICON, wt.HINSTANCE, wt.LPCWSTR, wt.UINT)
_proto(shell32.Shell_NotifyIconW, wt.BOOL, wt.DWORD, ctypes.POINTER(NOTIFYICONDATAW))


def instance_name(data_dir=DATA_DIR):
    """One Lectern per library: two different data folders don't get in each other's way."""
    return "Lectern-" + hashlib.sha1(str(data_dir).casefold().encode()).hexdigest()[:16]


def encode_paths(paths):
    return json.dumps([os.path.abspath(p) for p in paths]).encode()


def decode_paths(data):
    try:
        paths = json.loads(data)
    except ValueError:
        return []
    return [p for p in paths if isinstance(p, str)] if isinstance(paths, list) else []


class SingleInstance:
    """Held by the running Lectern; a second one hands over its files instead of starting."""

    def __init__(self, name=None):
        self.name = name or instance_name()
        self._mutex = None

    def acquire(self):
        handle = kernel32.CreateMutexW(None, False, f"Local\\{self.name}")
        if not handle:
            return True         # can't tell; better a second window than none
        if kernel32.WaitForSingleObject(handle, 0) in (0, 0x80):    # ours, or left by a crash
            self._mutex = handle
            return True
        kernel32.CloseHandle(handle)
        return False

    def hand_over(self, paths):
        hwnd = user32.FindWindowW(CLASS_NAME, self.name)
        if not hwnd:
            return False
        pid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        user32.AllowSetForegroundWindow(pid.value)      # or its window only blinks in the taskbar
        data = encode_paths(paths)
        buf = ctypes.create_string_buffer(data, len(data))
        cds = COPYDATASTRUCT(COPYDATA_OPEN, len(data), ctypes.cast(buf, ctypes.c_void_p))
        result = ctypes.c_size_t()
        ok = user32.SendMessageTimeoutW(hwnd, WM_COPYDATA, 0, ctypes.addressof(cds), 2, 5000, ctypes.byref(result))
        return bool(ok and result.value)

    def start_or_hand_over(self, paths, timeout=15.0):
        """True: go on and start. False: the running Lectern took over."""
        end = time.monotonic() + timeout
        while True:
            if self.acquire():
                return True
            if self.hand_over(paths):
                return False
            if time.monotonic() > end:
                log.warning("another Lectern holds the library but doesn't answer")
                return False
            time.sleep(0.2)     # it is just starting or just closing

    def release(self):
        if self._mutex:
            kernel32.ReleaseMutex(self._mutex)
            kernel32.CloseHandle(self._mutex)
            self._mutex = None


class ShellWindow:
    """``on_open(paths)``, ``on_quit()`` and ``on_save()`` are called on the main thread."""

    def __init__(self, on_open, on_quit, on_save, menu=(), name=None):
        self.on_open, self.on_quit, self.on_save = on_open, on_quit, on_save
        self.menu = menu            # [(label, callback)] for a right click on the icon
        self._tray = False
        self._taskbar_created = user32.RegisterWindowMessageW("TaskbarCreated")
        self._proc = WNDPROC(self._wndproc)     # must outlive the window
        module = kernel32.GetModuleHandleW(None)
        cls = WNDCLASSW(lpfnWndProc=self._proc, hInstance=module, lpszClassName=CLASS_NAME)
        user32.UnregisterClassW(CLASS_NAME, ctypes.c_void_p(module))
        user32.RegisterClassW(ctypes.byref(cls))
        # a normal top-level window, never shown: message-only windows get no "session ends" message
        self.hwnd = user32.CreateWindowExW(0, CLASS_NAME, name or instance_name(), 0, 0, 0, 0, 0,
                                           None, None, module, None)
        if not self.hwnd:
            raise ctypes.WinError(ctypes.get_last_error())

    def _wndproc(self, hwnd, msg, wparam, lparam):
        try:
            if msg == WM_COPYDATA:
                cds = ctypes.cast(lparam, ctypes.POINTER(COPYDATASTRUCT)).contents
                if cds.dwData == COPYDATA_OPEN:
                    from ..util import idle
                    idle(self.on_open, decode_paths(ctypes.string_at(cds.lpData, cds.cbData)))
                    return 1
            elif msg == WM_QUERYENDSESSION:
                self.on_save()
                return 1
            elif msg == WM_ENDSESSION:
                if wparam:
                    self.on_save()          # the process may be gone right after this returns
                return 0
            elif msg == WM_CLOSE:
                from ..util import idle
                idle(self.on_quit)
                return 0
            elif msg == WM_TRAY:
                from ..util import idle
                if lparam in (WM_LBUTTONUP, NIN_BALLOONUSERCLICK):
                    idle(self.on_open, [])
                elif lparam == WM_RBUTTONUP:
                    idle(self._popup)
                return 0
            elif msg == self._taskbar_created and self._tray:
                self._notify(NIM_ADD)       # Explorer was restarted
        except Exception:  # noqa: BLE001 - never let an exception out into Windows
            log.exception("window message %#x", msg)
        return user32.DefWindowProcW(hwnd, msg, wparam, lparam)

    # ------------------------------------------------------ notification area
    def _notify(self, what, title=None, text=None):
        nid = NOTIFYICONDATAW(cbSize=ctypes.sizeof(NOTIFYICONDATAW), hWnd=self.hwnd, uID=1,
                              uFlags=NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage=WM_TRAY,
                              hIcon=self._icon(), szTip=f"{APP_NAME} is playing")
        if text:
            nid.uFlags |= NIF_INFO
            nid.szInfoTitle, nid.szInfo = (title or APP_NAME)[:63], text[:255]
        return bool(shell32.Shell_NotifyIconW(what, ctypes.byref(nid)))

    def _icon(self):
        icon = shell32.ExtractIconW(None, sys.executable, 0) if getattr(sys, "frozen", False) else None
        return icon or user32.LoadIconW(None, 32512)

    def show_tray(self, title=None, text=None):
        """Show the icon, with a balloon if there is a text."""
        self._tray = self._notify(NIM_MODIFY if self._tray else NIM_ADD, title, text)
        log.info("icon in the notification area: %s", self._tray)
        return self._tray

    def hide_tray(self):
        if self._tray:
            self._notify(NIM_DELETE)
            self._tray = False

    def _popup(self):
        menu = user32.CreatePopupMenu()
        for i, (label, _cb) in enumerate(self.menu, 1):
            user32.AppendMenuW(menu, 0, i, label)
        pt = wt.POINT()
        user32.GetCursorPos(ctypes.byref(pt))
        user32.SetForegroundWindow(self.hwnd)       # else the menu stays open on a click elsewhere
        chosen = user32.TrackPopupMenu(menu, 0x100 | 0x2, pt.x, pt.y, 0, self.hwnd, None)    # RETURNCMD
        user32.PostMessageW(self.hwnd, 0, 0, 0)
        user32.DestroyMenu(menu)
        if chosen:
            self.menu[chosen - 1][1]()

    def close(self):
        self.hide_tray()
        if self.hwnd:
            user32.DestroyWindow(self.hwnd)
            self.hwnd = None


def main_window(title=APP_NAME):
    """The handle of Lectern's window. Ask before a menu is open: menus are windows with the same title."""
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(hwnd, _):
        text = ctypes.create_unicode_buffer(64)
        user32.GetClassNameW(wt.HWND(hwnd), text, 64)
        if text.value.startswith("gdk"):
            user32.GetWindowTextW(wt.HWND(hwnd), text, 64)
            if text.value == title and user32.IsWindowVisible(wt.HWND(hwnd)):
                found.append(hwnd)
        return True
    user32.EnumThreadWindows(kernel32.GetCurrentThreadId(), each, 0)
    return found[0] if found else None


def call_attention(hwnd):
    """Blink in the taskbar until the window is looked at, if it opened behind others: the first start takes
    long (Windows checks every file), and then Windows no longer lets the window come to the front."""
    if not hwnd or user32.GetForegroundWindow() == hwnd:
        return False
    info = FLASHWINFO(ctypes.sizeof(FLASHWINFO), hwnd, 0x2 | 0xC, 0, 0)      # FLASHW_TRAY, FLASHW_TIMERNOFG
    user32.FlashWindowEx(ctypes.byref(info))
    return True


def is_zoomed(hwnd):
    """Does Windows see the window as maximised? None: minimised or hidden."""
    hwnd = wt.HWND(hwnd)
    if user32.IsIconic(hwnd) or not user32.IsWindowVisible(hwnd):
        return None
    return bool(user32.IsZoomed(hwnd))


def show_in_explorer(path):
    """Open the folder with the file selected."""
    import subprocess
    # explorer reads its own command line: the quotes belong around the path, not the whole argument
    subprocess.Popen(f'explorer.exe /select,"{os.path.normpath(path)}"')
