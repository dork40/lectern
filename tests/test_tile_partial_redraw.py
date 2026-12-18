import pytest


class Bar:
    def __init__(self, f=0.0):
        self.f, self.calls = f, 0

    def get_fraction(self):
        return self.f

    def set_fraction(self, f):
        self.f, self.calls = f, self.calls + 1


class Btn:
    def __init__(self, name):
        self.name, self.calls = name, 0

    def get_icon_name(self):
        return self.name

    def set_icon_name(self, n):
        self.name, self.calls = n, self.calls + 1


def test_fraction_only_set_when_changed():
    lib = pytest.importorskip("lectern.ui.library")
    bar = Bar(0.5)
    lib.set_fraction(bar, 0.5)
    lib.set_fraction(bar, 0.5004)
    assert bar.calls == 0
    lib.set_fraction(bar, 0.51)
    assert bar.calls == 1 and bar.f == 0.51
    lib.set_fraction(bar, 1.0)
    assert bar.f == 1.0


def test_icon_only_set_when_changed():
    lib = pytest.importorskip("lectern.ui.library")
    b = Btn("media-playback-start-symbolic")
    lib.set_icon(b, "media-playback-start-symbolic")
    assert b.calls == 0
    lib.set_icon(b, "media-playback-pause-symbolic")
    assert b.calls == 1
