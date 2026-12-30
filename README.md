# Lectern, the Python version

Lectern is written in Rust since 1.0.0, see the branch [`main`](https://github.com/dork40/lectern). This branch keeps the
Python version going; both use the same library file.

A calm audiobook player for Linux and Windows, built with GTK 4, libadwaita and GStreamer.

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

> [!NOTE]
> Lectern on Linux is written in Rust since 1.0.0. The Windows version is still this Python one: same look, same
> library file. It gets fixes, but new things come to the Rust version first.

1. Download `Lectern-<version>-windows-x64.zip` from the newest
   [release](https://github.com/dork40/lectern/releases) that has one.
2. Right-click it, choose *Extract All*, and put the `Lectern` folder where you like.
3. Start `Lectern.exe` in it. Nothing else has to be installed.
4. The first time, Windows says *Windows protected your PC* and *Unknown publisher*: click *More info*, then
   *Run anyway*. The first start can take half a minute or longer, because Windows' virus protection checks
   every file, and it may do so again after it has updated itself. If the window opens behind another one, Lectern
   blinks in the taskbar. Otherwise it starts in about two seconds.

The warning comes because the program isn't signed (a certificate costs money every year). Get it only from the
release page above. If you'd rather not run an unsigned program, that is a fair choice. Where *Smart App Control*
is on, Windows doesn't run unsigned programs at all.

To update, replace the folder; your library is kept somewhere else (see the FAQ). To uninstall,
delete the folder.

It is the same app with the same look. What is different on Windows:

| | |
|---|---|
| Media keys, volume flyout, lock screen | Work through Windows' own media controls; next/previous move by chapter |
| Closing the window while a book plays | It goes on playing; click the Lectern icon in the notification area to get the window back |
| Turning the screen off (<kbd>Ctrl</kbd>+<kbd>B</kbd>) | Screen only, not the keyboard light. Hidden on computers that go to sleep with their screen |
| AirPlay | Linux only. Chromecast, Roku and DLNA are included |
| Volume boost | The basic limiter: about +9 dB at most, instead of up to +19 dB |
| *Open With* | Works; choose `Lectern.exe` yourself once, there is no installer that registers it |

**What has been tested:** every change is tried on GitHub's Windows Server 2025 machines, where the
finished program plays a made-up library without a sound card. The whole program was also tried by hand on a new
Windows 11 (26H2) in a virtual machine: download, updating from an older version, sound, media keys, sleep timer,
100, 125 and 150 % scaling. Casting to real devices, turning a real screen off, Windows 10 and an ordinary PC
have **not** been tested yet. Known limits: Windows' media controls call the program *Unknown app*, and
dragging the window to a screen edge and <kbd>Win</kbd>+<kbd>↑</kbd> did not snap it there; the maximise button and
a double-click on the title bar work.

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
- Python 3, GTK 4, libadwaita and GStreamer (base, good, bad, ugly, libav)
- Optional: `swh-plugins` for the best volume boost, `owntone-server` (AUR) for AirPlay,
  `playerctl` for command-line control

<details>
<summary><b>Full dependency list</b></summary>

```sh
sudo pacman -S --needed python python-gobject python-cairo python-mutagen gtk4 libadwaita gdk-pixbuf2 pango \
  gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav swh-plugins python-pychromecast \
  python-zeroconf python-build python-installer python-setuptools python-wheel python-pytest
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
| All of it on Windows | `%LOCALAPPDATA%\Lectern` |

**My TV isn't found when casting.** On Windows, allow Lectern on private networks when Windows
Firewall asks. On Linux, if a firewall blocks port 8765, Lectern notices and offers
the fix. For AirPlay, make sure Avahi is running.

**A book is missing on Windows.** Its path may be too long: Windows opens paths of 260 characters and more only if
that is switched on. Shorten the names of the folders, or run this in PowerShell as administrator and start
Lectern again: `Set-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem LongPathsEnabled 1`

**I closed the window but it's still playing.** That's on purpose, so media keys keep working.
Open Lectern again to get the window back.

## Running from source

```sh
python -m lectern                   # uses the system Python with the packages above
LECTERN_DEBUG=1 python -m lectern   # verbose logging
python -m pytest                    # tests
```

On Windows, use an [MSYS2](https://www.msys2.org) UCRT64 shell with the packages listed in
[`windows.yml`](.github/workflows/windows.yml); `packaging/windows/build.sh` makes the program folder
and the zip.

`scripts/make-sample-library.sh <dir>` makes a small synthetic library to try the app with.

## License

GPL-3.0-or-later

In short: free to use, change and fork, without any warranty, and at your own risk.
See the [disclaimer](DISCLAIMER.md).

The Windows download also contains GTK, GStreamer, Python and other libraries; their licences and
sources are listed in its `licenses` folder.
