# Lectern

A calm audiobook player for Linux, written in Rust with GTK 4, libadwaita and GStreamer.

![Library](docs/screenshots/library.png)

| Now playing | Book details | Sleep timer |
|---|---|---|
| ![Now playing](docs/screenshots/now-playing.png) | ![Book](docs/screenshots/book.png) | ![Sleep timer](docs/screenshots/sleep-timer.png) |

<!-- Screenshots are rendered from a synthetic sample library by scripts/screenshots.sh -->

## What it does

- Plays `.m4b`, `.m4a`, `.mp3`, `.ogg`, `.opus`, `.flac`, and folders of files as one book
- Reads chapters from m4b/m4a, MP3 and Ogg/FLAC files; in folder books each file is a chapter
- Remembers exactly where you stopped, for every book
- Speed from 0.5× to 3× with natural pitch, skip silence, bookmarks with notes, undo after a jump
- Sleep timer with presets, "end of chapter", a gentle fade-out and a short rewind
- Volume boost that gets properly loud without clipping, voice clarity EQ and a night mode
- Play on your TV or speakers: Chromecast, AirPlay, DLNA/UPnP and older Rokus
- Turn off the screen and keyboard light while the book keeps playing (<kbd>Ctrl</kbd>+<kbd>B</kbd>)
- Finds covers for you, or uses the ones in your folders
- Media keys, GNOME/KDE media widgets, Waybar and `playerctl` all work (MPRIS)
- Listening stats: today, this week, streak, books finished
- Follows your light/dark theme and adapts from phone width to fullscreen

## Written in Rust

Lectern 1.0 is the same app as before, written again in Rust. It looks the same, and it goes on with the same library,
places, bookmarks, statistics and settings. You can go back to the last Python version (0.10.1) and lose nothing.

Measured with 401 made-up books in 2,383 files on a Ryzen 7 laptop:

| | Python version | Rust version |
|---|---|---|
| Start until the window is there | 0.72 s | 0.26 s |
| First scan of the library | 0.80 s | 0.32 s |
| Memory while nothing plays | 199 MB | 170 MB |
| Processor while playing | 0.8 % of one core | 0.7 % |

How it was measured, and a test for every feature: [PARITY.md](PARITY.md). The Python version lives on in the branch
[`python`](https://github.com/dork40/lectern/tree/python).

Known limits:

- Playing on Chromecast, Roku, DLNA and AirPlay was tested against programs that act like these devices, not yet on real
  ones since the rewrite.
- A Chromecast gets a converted stream when the speed isn't 1×; before, it played the original file faster.
- The package is for 64-bit PCs (x86_64), and it needs GTK 4.18 and libadwaita 1.8 or newer.

## Install (Arch Linux)

One command (run it again to update):

```sh
curl -fsSL https://dork40.github.io/lectern | bash
```

Like to read the script first? It's [short](https://github.com/dork40/dork40.github.io/blob/main/lectern):
it adds the signed [dork40 pacman repo](https://github.com/dork40/arch-repo) and runs
`sudo pacman -S lectern`, so pacman shows you what it installs and updates come with
`sudo pacman -Syu`.

Other ways:

- Download the package from the [latest release](https://github.com/dork40/lectern/releases/latest)
  and install it with `sudo pacman -U lectern-*.pkg.tar.zst`.
- Build from source, which also sets up the optional extras (AirPlay, firewall rule for casting):

  ```sh
  ./install.sh          # dependencies, build, tests and install in one go
  ./install.sh --run    # same, then start Lectern
  ./install.sh --remove # uninstall (keeps your library data)
  ```

  `install.sh` wraps `makepkg -si`, which you can also run directly.

## Windows

There is a [download for Windows](https://github.com/dork40/lectern/releases/tag/v0.10.2-windows) (64-bit). It is the Python
version, 0.10.2: the same look, but new things come to the Rust version first. Unpack the zip and start `Lectern.exe`. The program isn't
signed, so Windows warns the first time: click *More info*, then *Run anyway*.

## Privacy & security

- **Your library stays on your computer.** No account, no analytics. Progress, bookmarks and
  settings live in a local SQLite database.
- **Cover search** sends a book's title and author to iTunes, Open Library or Google Books only
  for books without a cover, or when you use Find Cover. No API keys or sign-in.
- **Casting stays on your local network.** While casting, Lectern serves only the book being
  played, on TCP port 8765, behind random URLs. If you use the installer to open the port, the
  rule is limited to your local network.
- **Your files are left alone.** Writing tags or covers into audio files is off by default and
  always asks first.
- **Signed packages** come from the [dork40 Arch repo](https://github.com/dork40/arch-repo),
  which pacman verifies automatically.

## Requirements

- Arch Linux or an Arch-based distro for the package. Running from source works anywhere with
  the dependencies below.
- GTK 4.18, libadwaita 1.8 and GStreamer (base, good, bad, ugly, libav); Rust 1.92 or newer to build it
- Optional: `swh-plugins` for the best volume boost, `owntone-server` (AUR) for AirPlay,
  `playerctl` for command-line control

<details>
<summary><b>Full dependency list</b></summary>

```sh
sudo pacman -S --needed base-devel rust glib2-devel gtk4 libadwaita gdk-pixbuf2 pango sqlite \
  gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav swh-plugins
```

The playback chain uses `playbin`, `scaletempo`, `equalizer-10bands`, `level`, `volume`,
`audioamplify` and `rglimiter`. `gst-plugins-bad`, `gst-plugins-ugly` and `gst-libav` cover the
codecs (AAC/M4B, MP3, Opus and others) and the LADSPA bridge for the `swh-plugins` limiter.

</details>

<details>
<summary><b>Playing on a TV or speaker</b></summary>

The "Play On" menu (cast icon in the now-playing view) lists what Lectern finds on your network:

- **Chromecast / Google TV / Android TV** and Nest speakers. These play the original files.
- **AirPlay TVs and speakers**, including Roku TVs, many Samsung/LG/Sony/Vizio TVs and HomePods,
  through a private [OwnTone](https://owntone.github.io/owntone-server/) instance. The first time,
  the TV shows a 4-digit code to type into Lectern. Needs Avahi; `install.sh` sets up the rest.
- **Older Rokus** with the "Play on Roku" receiver, and **DLNA/UPnP** renderers (most smart TVs,
  Sonos, Kodi).

Speed, boost, chapters, bookmarks, the sleep timer and progress saving keep working while
casting. "This Computer" brings playback back to your speakers at the same spot.

</details>

<details>
<summary><b>Volume boost, measured</b></summary>

A compressor evens out the narration and a look-ahead limiter holds peaks at −1 dBFS, so it
doesn't clip. On real LibriVox narration:

| Slider | Quiet recording | Already-mastered audiobook |
|---|---|---|
| 150% | +11.5 dB | +6.0 dB |
| 200% | +16.1 dB | +8.1 dB |
| 300% | +18.8 dB | +9.8 dB |

Without `swh-plugins` a basic soft limiter is used instead (about +9 dB at most).

</details>

### Keyboard shortcuts

| Key | Action |
|---|---|
| <kbd>Space</kbd> | Play / pause |
| <kbd>←</kbd> / <kbd>→</kbd> | Skip back / forward |
| <kbd>Shift</kbd>+<kbd>←</kbd> / <kbd>→</kbd> | Small skip back / forward |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search |
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | Sleep timer |
| <kbd>Ctrl</kbd>+<kbd>B</kbd> | Turn off screen and keyboard light |
| <kbd>Ctrl</kbd>+<kbd>D</kbd> | Add bookmark |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo the last jump |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Rescan library |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Preferences |
| <kbd>Ctrl</kbd>+<kbd>?</kbd> | Keyboard shortcuts |
| <kbd>Esc</kbd> | Close the now-playing view |

## FAQ

**Where is my data?**

| What | Where |
|---|---|
| Library, progress, settings (SQLite) | `~/.local/share/lectern/library.db` |
| Cover cache | `~/.cache/lectern/covers/` |
| Logs | `~/.local/state/lectern/lectern.log` |

**My TV isn't found when casting.** If a firewall blocks port 8765, Lectern notices and offers
the fix. For AirPlay, make sure Avahi is running.

**I closed the window but it's still playing.** That's on purpose, so media keys keep working.
Open Lectern again to get the window back.

## Running from source

```sh
cargo run --release                   # with the packages above
LECTERN_DEBUG=1 cargo run --release   # verbose logging
cargo test                            # tests
tests/rust/run_window_tests.sh        # the real window, on a display of its own and without sound
```

`crates/core` is everything without a window, `crates/app` the app. `lectern/` is the Python version: its style sheet and
icons are used by both, and the tests compare the two.

`scripts/make-sample-library.sh <dir>` makes a small synthetic library to try the app with.

## License

GPL-3.0-or-later

In short: free to use, change and fork, without any warranty, and at your own risk.
See the [disclaimer](DISCLAIMER.md).
