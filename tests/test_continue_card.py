"""The button on the Continue Listening card showed a pause sign while the book played, but a click only ever
meant play."""
from types import SimpleNamespace

import pytest
import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Gdk  # noqa: E402

from lectern.app import Application  # noqa: E402
from lectern.models import Book  # noqa: E402
from lectern.ui.library import HeroCard  # noqa: E402

if Gdk.Display.get_default() is None:
    pytest.skip("needs a display", allow_module_level=True)

PLAY, PAUSE = "media-playback-start-symbolic", "media-playback-pause-symbolic"


class Player:
    def __init__(self, book, playing):
        self.book, self.playing = book, playing

    def play(self):
        self.playing = True

    def pause(self):
        self.playing = False


def card(loaded, playing):
    app = SimpleNamespace(player=Player(loaded, playing), started=[])

    def play_book(book):
        if app.player.book.id == book.id:
            Application.play_book(app, book)
        else:
            app.started.append(book.id)

    app.play_book = play_book
    return app, HeroCard(app, book(1))


def book(number):
    return Book(id=number, path=f"/books/{number}.m4b", kind="file", title=f"Book {number}", duration=100.0, position=20.0)


def shows(hero):
    hero.update(hero.book)      # the library does this when the player's state changes
    return hero.play.get_icon_name()


def test_the_button_plays_and_pauses():
    app, hero = card(book(1), playing=False)
    assert shows(hero) == PLAY
    hero.play.emit("clicked")
    assert app.player.playing
    assert shows(hero) == PAUSE
    hero.play.emit("clicked")
    assert not app.player.playing
    assert shows(hero) == PLAY


def test_the_button_starts_its_own_book_while_another_one_plays():
    app, hero = card(book(2), playing=True)
    assert shows(hero) == PLAY
    hero.play.emit("clicked")
    assert app.started == [1] and app.player.playing


def test_the_tooltip_says_what_a_click_does():
    app, hero = card(book(1), playing=False)
    shows(hero)
    assert hero.play.get_tooltip_text() == "Resume"
    app.player.play()
    shows(hero)
    assert hero.play.get_tooltip_text() == "Pause"
