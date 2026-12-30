"""The desktop's player display and devices on the network keep a picture by its address, so a cover that
was replaced by another with the same name needs a new one."""
import os
import subprocess
import sys
from types import SimpleNamespace
from urllib.parse import unquote, urlsplit

import pytest
from test_replaced_cover import BLUE, RED, load, paint, scanned, textures, ui  # noqa: F401 - fixtures

from gi.repository import Gio, GLib, GObject

from lectern import mpris
from lectern.cast import MediaServer


class Player(GObject.Object):
    __gsignals__ = {n: (GObject.SignalFlags.RUN_FIRST, None, ()) for n in
                    ("state-changed", "book-changed", "chapter-changed", "rate-changed", "seeked")}
    chapter, chapter_index, playing, rate, volume, position, duration = None, -1, False, 1.0, 1.0, 0.0, 60.0


@pytest.fixture
def display(monkeypatch, tmp_path):
    """Asks a real MprisService over a private bus: (address now, addresses it announced)."""
    if sys.platform == "win32":
        pytest.skip("no D-Bus on Windows, see lectern/win/media.py")
    monkeypatch.setattr(mpris, "ART_LINKS", tmp_path / "art", raising=False)
    monkeypatch.setenv("LECTERN_NON_UNIQUE", "1")
    bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"], stdout=subprocess.PIPE, text=True)
    address = bus.stdout.readline().strip()
    flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
    ours, theirs = (Gio.DBusConnection.new_for_address_sync(address, flags, None, None) for _ in "ab")
    monkeypatch.setattr(mpris.Gio, "bus_own_name", lambda *_: 0)
    monkeypatch.setattr(mpris.Gio, "bus_unown_name", lambda *_: None)
    player, told = Player(), []
    services = []

    def start():
        """Lectern starts (again), the display keeps running."""
        if services:
            services[-1].close()
        services.append(mpris.MprisService(None, player))
        services[-1]._on_bus(ours, "")
    start()
    theirs.signal_subscribe(None, "org.freedesktop.DBus.Properties", "PropertiesChanged", mpris.OBJECT_PATH, None,
                            Gio.DBusSignalFlags.NONE,
                            lambda *a: told.append(a[5].unpack()[1].get("Metadata", {}).get("mpris:artUrl")))

    def ask():
        got = []
        theirs.call(ours.get_unique_name(), mpris.OBJECT_PATH, "org.freedesktop.DBus.Properties", "Get",
                    GLib.Variant("(ss)", (mpris.PLAYER_IFACE, "Metadata")), None, Gio.DBusCallFlags.NONE, 5000, None,
                    lambda c, r: got.append(c.call_finish(r).unpack()[0]))
        while not got:
            GLib.MainContext.default().iteration(True)
        return got[0].get("mpris:artUrl")
    yield SimpleNamespace(player=player, ask=ask, told=told, restart=start)
    services[-1].close()
    for c in (ours, theirs):
        c.set_exit_on_close(False)
        c.close_sync(None)
    bus.terminate()
    bus.communicate()


def book(image):
    return SimpleNamespace(id=1, path="b", title="Winter", author="", tracks=[], chapters=[], cover_path=str(image))


def content(address):
    with open(unquote(urlsplit(address).path), "rb") as f:
        return f.read()


def test_the_display_is_given_a_new_address(textures, scanned, display, tmp_path):  # noqa: F811
    image = tmp_path / "my cover #1.png"
    display.player.book = book(image)
    seen = []
    for when, color in ((1000, RED), (2000, BLUE), (3000, RED)):
        paint(image, color, when)
        for name in scanned(display.player.book):
            if name == "book-changed":
                display.player.emit(name)
        load(textures, image)
        seen.append(display.ask())
        assert content(seen[-1]) == image.read_bytes()
        assert display.ask() == seen[-1]
    assert seen[0] == Gio.File.new_for_path(str(image)).get_uri()
    assert len(set(seen)) == 3
    assert display.told == seen[1:]
    assert len(os.listdir(tmp_path / "art")) == 1        # the ones from before are not kept


def test_the_address_after_a_restart(textures, display, tmp_path, monkeypatch):  # noqa: F811
    def restart():
        monkeypatch.setattr(ui, "TEXTURES", ui.TextureCache())
        display.restart()
    image, other = tmp_path / "cover.png", tmp_path / "other.png"
    paint(image, RED, 1000)
    paint(other, RED, 1000)
    display.player.book = book(image)
    first = display.ask()
    restart()
    assert display.ask() == first            # never replaced: the plain one
    paint(image, BLUE, 2000)
    ui.TEXTURES.invalidate(str(image))
    replaced = display.ask()
    restart()
    assert display.ask() == replaced != first
    paint(image, RED, 3000)                  # once more, while Lectern was closed
    restart()
    assert display.ask() not in (first, replaced)
    assert content(display.ask()) == image.read_bytes()
    display.player.book = book(other)
    assert display.ask() == Gio.File.new_for_path(str(other)).get_uri()


def test_no_place_for_the_link(textures, display, tmp_path, monkeypatch):  # noqa: F811
    image = tmp_path / "cover.png"
    paint(image, RED, 1000)
    (tmp_path / "file").write_text("")
    monkeypatch.setattr(mpris, "ART_LINKS", tmp_path / "file" / "art", raising=False)
    display.player.book = book(image)
    textures.invalidate(str(image))
    assert display.ask() == Gio.File.new_for_path(str(image)).get_uri()


def test_a_device_is_given_a_new_address(tmp_path):
    image = tmp_path / "cover.png"
    server = MediaServer(port=0)
    try:
        paint(image, RED, 1000)
        first = server.url(str(image), "127.0.0.1")
        assert server.url(str(image), "127.0.0.1") == first
        paint(image, BLUE, 2000)
        assert server.url(str(image), "127.0.0.1") != first
    finally:
        server.shutdown()
