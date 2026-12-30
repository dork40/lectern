"""Keeping the computer awake while a book plays, and turning the screen off."""
import ctypes
import logging
from ctypes import wintypes as wt

log = logging.getLogger(__name__)

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

ES_CONTINUOUS, ES_SYSTEM_REQUIRED = 0x80000000, 1
WM_SYSCOMMAND, SC_MONITORPOWER, HWND_BROADCAST = 0x112, 0xF170, 0xFFFF

kernel32.SetThreadExecutionState.restype = wt.DWORD
kernel32.SetThreadExecutionState.argtypes = [wt.DWORD]
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]


class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]


class SleepInhibitor:
    """Same interface as screen.SleepInhibitor. Windows ties the request to the calling thread,
    so it must always be the main one."""

    def __init__(self):
        self.active = False

    def set(self, active):
        active = bool(active)
        if active == self.active:
            return
        if kernel32.SetThreadExecutionState(ES_CONTINUOUS | (ES_SYSTEM_REQUIRED if active else 0)):
            self.active = active
        else:
            log.info("cannot change the sleep setting")


def last_input():
    info = LASTINPUTINFO(cbSize=ctypes.sizeof(LASTINPUTINFO))
    user32.GetLastInputInfo(ctypes.byref(info))
    return info.dwTime


def modern_standby():
    """True on computers that go to sleep when their screen goes off ("Modern Standby")."""
    caps = (ctypes.c_ubyte * 256)()       # SYSTEM_POWER_CAPABILITIES; AoAc is its 21st flag
    try:
        if not ctypes.WinDLL("powrprof").GetPwrCapabilities(ctypes.byref(caps)):
            return False
    except (OSError, AttributeError):
        return False
    return bool(caps[20])


class WindowsScreen:
    """Screen off until the keyboard or mouse is used (Windows wakes it by itself)."""

    name = "Windows"

    def __init__(self):
        if modern_standby():
            raise RuntimeError("turning the screen off would put this computer to sleep")
        self._input_at = None

    def off(self):
        self._input_at = last_input()
        user32.PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, 2)

    def is_off(self):
        return self._input_at is not None and last_input() == self._input_at

    def woke(self):
        self._input_at = None
