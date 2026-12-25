"""Watching library folders on Windows.

One recursive ReadDirectoryChangesW per library folder. Gio's monitor would need a handle on every
single folder, and Windows then refuses to rename or move the folders above an open one.
"""
import ctypes
import logging
import os
import threading
from ctypes import wintypes as wt

from ..paths import skip_dir

log = logging.getLogger(__name__)

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
INVALID_HANDLE = ctypes.c_void_p(-1).value
CHANGES = 0x1 | 0x2 | 0x8 | 0x10        # file names, folder names, size, last write


class OVERLAPPED(ctypes.Structure):
    _fields_ = [("Internal", ctypes.c_size_t), ("InternalHigh", ctypes.c_size_t), ("Offset", wt.DWORD),
                ("OffsetHigh", wt.DWORD), ("hEvent", wt.HANDLE)]


kernel32.CreateFileW.restype = wt.HANDLE
kernel32.CreateFileW.argtypes = [wt.LPCWSTR, wt.DWORD, wt.DWORD, wt.LPVOID, wt.DWORD, wt.DWORD, wt.HANDLE]
kernel32.CreateEventW.restype = wt.HANDLE
kernel32.CreateEventW.argtypes = [wt.LPVOID, wt.BOOL, wt.BOOL, wt.LPCWSTR]
kernel32.SetEvent.argtypes = [wt.HANDLE]
kernel32.ResetEvent.argtypes = [wt.HANDLE]
kernel32.CloseHandle.argtypes = [wt.HANDLE]
kernel32.CancelIoEx.argtypes = [wt.HANDLE, wt.LPVOID]
kernel32.WaitForMultipleObjects.argtypes = [wt.DWORD, ctypes.POINTER(wt.HANDLE), wt.BOOL, wt.DWORD]
kernel32.WaitForMultipleObjects.restype = wt.DWORD
kernel32.GetOverlappedResult.argtypes = [wt.HANDLE, ctypes.POINTER(OVERLAPPED), ctypes.POINTER(wt.DWORD), wt.BOOL]
kernel32.ReadDirectoryChangesW.argtypes = [wt.HANDLE, wt.LPVOID, wt.DWORD, wt.BOOL, wt.DWORD,
                                           ctypes.POINTER(wt.DWORD), ctypes.POINTER(OVERLAPPED), wt.LPVOID]


def changed_names(raw):
    """The relative paths in a FILE_NOTIFY_INFORMATION buffer."""
    names, at = [], 0
    while at + 12 <= len(raw):
        step = int.from_bytes(raw[at:at + 4], "little")
        size = int.from_bytes(raw[at + 8:at + 12], "little")
        names.append(raw[at + 12:at + 12 + size].decode("utf-16-le", "replace"))
        if not step:
            break
        at += step
    return names


def relevant(name):
    return not any(skip_dir(part) for part in name.replace("/", "\\").split("\\"))


class TreeWatch:
    """Calls ``on_change(path)`` from its own thread until ``cancel()``."""

    def __init__(self, root, on_change):
        self.root = root
        self._on_change = on_change
        self._handle = kernel32.CreateFileW(root, 1, 7, None, 3, 0x02000000 | 0x40000000, None)
        if self._handle in (None, INVALID_HANDLE):
            raise ctypes.WinError(ctypes.get_last_error())
        self._stop = kernel32.CreateEventW(None, True, False, None)
        self._thread = threading.Thread(target=self._run, daemon=True, name="library-watch")
        self._thread.start()

    def _run(self):
        buf = ctypes.create_string_buffer(64 * 1024)
        done = kernel32.CreateEventW(None, True, False, None)
        events = (wt.HANDLE * 2)(self._stop, done)
        got = wt.DWORD()
        try:
            while True:
                kernel32.ResetEvent(done)
                ov = OVERLAPPED(hEvent=done)
                if not kernel32.ReadDirectoryChangesW(self._handle, buf, len(buf), True, CHANGES, None,
                                                      ctypes.byref(ov), None):
                    log.info("stopped watching %s", self.root)
                    return
                first = kernel32.WaitForMultipleObjects(2, events, False, 0xFFFFFFFF)
                if first != 1:
                    kernel32.CancelIoEx(self._handle, ctypes.byref(ov))
                    kernel32.GetOverlappedResult(self._handle, ctypes.byref(ov), ctypes.byref(got), True)
                    return
                if not kernel32.GetOverlappedResult(self._handle, ctypes.byref(ov), ctypes.byref(got), False):
                    log.info("stopped watching %s (folder or drive gone)", self.root)
                    return
                # an empty answer means more changes than fit: something did change
                names = changed_names(buf.raw[:got.value]) if got.value else ["?"]
                hit = next((n for n in names if relevant(n)), None)
                if hit is not None:
                    self._on_change(os.path.join(self.root, hit))
        finally:
            kernel32.CloseHandle(self._handle)
            kernel32.CloseHandle(done)

    def cancel(self):
        if self._stop:
            kernel32.SetEvent(self._stop)
            self._thread.join(2)
            if not self._thread.is_alive():
                kernel32.CloseHandle(self._stop)
            self._stop = None
