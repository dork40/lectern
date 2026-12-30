"""Windows' own media controls: media keys, the volume flyout, the lock screen, headset buttons.

The counterpart of mpris.py. "Next" and "previous" move by chapter there as well. This talks to
Windows.Media.SystemMediaTransportControls through ctypes: the ready-made Python packages for it
don't exist for the Python that GTK on Windows needs, and it is a handful of calls.
"""
import ctypes
import logging
import os
import uuid
from ctypes import wintypes as wt

from ..util import idle

log = logging.getLogger(__name__)

HRESULT = ctypes.c_long
PLAY, PAUSE, STOP, NEXT, PREVIOUS = 0, 1, 2, 6, 7
CLOSED, PLAYING, PAUSED = 0, 3, 4
MUSIC = 1

combase = ctypes.WinDLL("combase")
combase.WindowsCreateString.argtypes = [wt.LPCWSTR, wt.UINT, ctypes.POINTER(ctypes.c_void_p)]
combase.WindowsDeleteString.argtypes = [ctypes.c_void_p]


class GUID(ctypes.Structure):
    _fields_ = [("raw", ctypes.c_ubyte * 16)]

    def __init__(self, text):
        super().__init__((ctypes.c_ubyte * 16)(*uuid.UUID(text).bytes_le))


IID_IUNKNOWN = GUID("00000000-0000-0000-c000-000000000046")
IID_AGILE = GUID("94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90")
IID_INTEROP = GUID("ddb0472d-c911-4a1f-86d9-dc3d71a95f5a")
IID_CONTROLS = GUID("99fa3ff4-1742-42a6-902e-087d41f965ec")
IID_MUSIC2 = GUID("00368462-97d3-44b9-b00f-008afcefaf18")
IID_BUTTON_HANDLER = GUID("0557e996-7b23-5bae-aa81-ea0d671143a4")
IID_STREAM = GUID("905a0fe1-bc53-11df-8c49-001e4fc686da")
IID_STREAM_REF = GUID("857309dc-3fbf-4e7d-986f-ef3b1a07a964")


def _check(hr):
    if hr < 0:
        raise OSError(f"Windows media controls: {hr & 0xFFFFFFFF:#010x}")


class Com:
    """A COM pointer whose methods are called by their place in the interface."""

    def __init__(self, ptr):
        self.ptr = ptr

    def call(self, index, *args, types=()):
        table = ctypes.cast(self.ptr, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
        fn = ctypes.WINFUNCTYPE(HRESULT, ctypes.c_void_p, *types)(table[index])
        _check(fn(self.ptr, *args))

    def put(self, index, value, ctype):
        self.call(index, value, types=(ctype,))

    def get(self, index, ctype=ctypes.c_void_p):
        out = ctype()
        self.call(index, ctypes.byref(out), types=(ctypes.c_void_p,))
        return out.value

    def child(self, index):
        return Com(self.get(index))

    def query(self, iid):
        out = ctypes.c_void_p()
        self.call(0, ctypes.byref(iid), ctypes.byref(out), types=(ctypes.c_void_p, ctypes.c_void_p))
        return Com(out.value)

    def put_text(self, index, text):
        h = _hstring(text)
        try:
            self.put(index, h, ctypes.c_void_p)
        finally:
            combase.WindowsDeleteString(h)

    def release(self):
        if self.ptr:
            table = ctypes.cast(self.ptr, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
            ctypes.WINFUNCTYPE(ctypes.c_ulong, ctypes.c_void_p)(table[2])(self.ptr)
            self.ptr = None


def _hstring(text):
    h = ctypes.c_void_p()
    units = len(text.encode("utf-16-le", "replace")) // 2
    _check(combase.WindowsCreateString(text, units, ctypes.byref(h)))
    return h


def _factory(name, iid):
    h, out = _hstring(name), ctypes.c_void_p()
    try:
        _check(combase.RoGetActivationFactory(h, ctypes.byref(iid), ctypes.byref(out)))
    finally:
        combase.WindowsDeleteString(h)
    return Com(out.value)


_QI = ctypes.WINFUNCTYPE(HRESULT, ctypes.c_void_p, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))
_REF = ctypes.WINFUNCTYPE(ctypes.c_ulong, ctypes.c_void_p)
_INVOKE = ctypes.WINFUNCTYPE(HRESULT, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p)


class _HandlerTable(ctypes.Structure):
    _fields_ = [("query", _QI), ("add_ref", _REF), ("release", _REF), ("invoke", _INVOKE)]


class ButtonHandler:
    """The COM object Windows calls (on a thread of its own) when a button is pressed.
    It lives as long as the app, so the reference count is only for show."""

    def __init__(self, on_button):
        self._on_button = on_button
        self._table = _HandlerTable(_QI(self._query), _REF(lambda _s: 2), _REF(lambda _s: 1), _INVOKE(self._invoke))
        self._object = ctypes.pointer(self._table)          # a COM object: a pointer to its table
        self.ptr = ctypes.addressof(self._object)

    def _query(self, this, iid, out):
        wanted = bytes(iid.contents.raw)
        if wanted in (bytes(IID_IUNKNOWN.raw), bytes(IID_AGILE.raw), bytes(IID_BUTTON_HANDLER.raw)):
            out[0] = this
            return 0
        out[0] = None
        return -2147467262      # E_NOINTERFACE

    def _invoke(self, _this, _sender, args):
        try:
            idle(self._on_button, Com(args).get(6, ctypes.c_int))
        except Exception:  # noqa: BLE001 - never let an exception out into Windows
            log.exception("media button")
        return 0


class MediaControls:
    """Same use as mpris.MprisService: create it once, close() at the end."""

    def __init__(self, app, player, hwnd):
        self.app, self.player = app, player
        self._smtc = None
        try:
            self._setup(hwnd)
        except (OSError, AttributeError) as e:      # e.g. Windows Server or "N" editions without it
            log.warning("no media controls: %s", e)
            self._smtc = None
            return
        player.connect("state-changed", lambda *_: self._sync())
        player.connect("book-changed", lambda *_: self._sync(text=True))
        player.connect("chapter-changed", lambda *_: self._sync(text=True))
        self._sync(text=True)

    @property
    def available(self):
        return self._smtc is not None

    def _setup(self, hwnd):
        combase.RoInitialize(0)         # GTK has done this on its main thread already; harmless
        interop = _factory("Windows.Media.SystemMediaTransportControls", IID_INTEROP)
        out = ctypes.c_void_p()
        interop.call(6, hwnd, ctypes.byref(IID_CONTROLS), ctypes.byref(out),
                     types=(wt.HWND, ctypes.c_void_p, ctypes.c_void_p))
        interop.release()
        self._smtc = Com(out.value)
        self._updater = self._smtc.child(8)
        self._handler = ButtonHandler(self._pressed)
        self._token = ctypes.c_int64()
        self._smtc.call(32, self._handler.ptr, ctypes.byref(self._token), types=(ctypes.c_void_p, ctypes.c_void_p))
        for index in (13, 15, 17):      # play, stop, pause
            self._smtc.put(index, 1, ctypes.c_ubyte)

    def _pressed(self, button):
        p = self.player
        if button == PLAY:
            p.play() if p.book else self.app.activate_action("resume-last", None)
        elif button in (PAUSE, STOP):
            p.pause()
        elif button == NEXT:
            p.next_chapter()
        elif button == PREVIOUS:
            p.previous_chapter()

    def _sync(self, text=False):
        if self._smtc is None:
            return
        p = self.player
        book = p.book
        try:
            self._smtc.put(11, 1 if book else 0, ctypes.c_ubyte)
            self._smtc.put(7, CLOSED if not book else PLAYING if p.playing else PAUSED, ctypes.c_int)
            if text and book:
                self._smtc.put(27, 1 if p.chapter_index + 1 < len(book.chapters) else 0, ctypes.c_ubyte)
                self._smtc.put(25, 1, ctypes.c_ubyte)
                self._show(book, p.chapter)
        except OSError as e:
            log.info("%s", e)

    def _show(self, book, chapter):
        up = self._updater
        up.put(7, MUSIC, ctypes.c_int)
        music = up.child(12)
        music2 = music.query(IID_MUSIC2)
        try:
            music.put_text(7, chapter.title if chapter is not None and len(book.chapters) > 1 else book.title)
            music.put_text(11, book.author or "")
            music2.put_text(7, book.title)
        finally:
            music2.release()
            music.release()
        try:
            self._show_cover(book.cover_path)
        except OSError as e:
            log.info("cover for the media controls: %s", e)
        up.call(17)

    def _show_cover(self, path):
        if not path or not os.path.isfile(path):
            self._updater.put(11, None, ctypes.c_void_p)
            return
        # a copy in memory: Windows would keep the file itself open, and a new cover couldn't replace it
        with open(path, "rb") as f:
            data = f.read()
        shlwapi, shcore = ctypes.WinDLL("shlwapi"), ctypes.WinDLL("shcore")
        shlwapi.SHCreateMemStream.restype = ctypes.c_void_p
        shlwapi.SHCreateMemStream.argtypes = [ctypes.c_char_p, wt.UINT]
        memory = Com(shlwapi.SHCreateMemStream(data, len(data)))
        if not memory.ptr:
            raise OSError("out of memory")
        stream = ctypes.c_void_p()
        try:
            _check(shcore.CreateRandomAccessStreamOverStream(ctypes.c_void_p(memory.ptr), 0, ctypes.byref(IID_STREAM),
                                                             ctypes.byref(stream)))
        finally:
            memory.release()
        stream = Com(stream.value)
        statics = _factory("Windows.Storage.Streams.RandomAccessStreamReference", IID_STREAM_REF)
        ref = ctypes.c_void_p()
        try:
            statics.call(8, stream.ptr, ctypes.byref(ref), types=(ctypes.c_void_p, ctypes.c_void_p))
            ref = Com(ref.value)
            self._updater.put(11, ref.ptr, ctypes.c_void_p)
            ref.release()
        finally:
            statics.release()
            stream.release()

    def close(self):
        if self._smtc is None:
            return
        try:
            self._smtc.put(11, 0, ctypes.c_ubyte)
            self._smtc.call(33, self._token.value, types=(ctypes.c_int64,))
        except OSError as e:
            log.info("%s", e)
        self._updater.release()
        self._smtc.release()
        self._smtc = None
