# Lectern in Rust: what the Python version does, and what the Rust one does

Every feature, setting, shortcut, command-line option, media-key action and stored file of the Python
version (0.10.0, main at ffd8b6c), taken from its code and tests.

- **done**: works like the Python version, and the test named beside it proves it
- **partial**: works, but something named in the row is still missing or not proven
- **missing**: not in the Rust version yet

`scripts/parity.py` counts the rows and checks that every test named here exists.

Not in the list: syncing with Smart AudioBook Player. The desktop app never had it, only Lectern for
Android does.


## Command line, start and stop

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| A1 | `lectern` opens the window; a second start brings the running window forward (application ID `io.github.dork40.Lectern`) | app.py | missing | |
| A2 | `lectern FILE\|FOLDER` / Open With (`%F`): plays the book it belongs to, imports it if needed, opens Now Playing; “Lectern can't play that file” | app.py do_open | missing | |
| A3 | GApplication options `--help`, `--gapplication-service`; nothing else on the command line | app.py main | missing | |
| A4 | SIGTERM, SIGINT, SIGHUP: save the place, then quit | app.py _on_signal | missing | |
| A5 | Last book is loaded, paused, at its place | app.py _restore_last_book | missing | |
| A6 | Window closed while playing: keeps playing, one-time notification; opening again brings it back | app.py keep_playing_in_background | missing | |
| A7 | Place saved every 3 s, on pause, seek while paused, book change and quit | app.py _autosave, save_progress | missing | |
| A8 | `lectern.log` (1 MB, 3 old ones), `LECTERN_DEBUG` | log.py | missing | |
| A9 | Test switches `LECTERN_NON_UNIQUE`, `LECTERN_AUDIO_SINK`, `LECTERN_SCREENSHOT`, `_VIEW`, `_DELAY`, `_FILTER`, `_QUERY`, `_FULLSCREEN` | window.py, player.py | missing | |
| A10 | Window size and maximized kept, except on tiling desktops | window.py _save_geometry | missing | |
| A11 | Start stops cleanly without a display | app.py do_shutdown | missing | |

## Files that are read and written

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| F1 | `$XDG_DATA_HOME/lectern/library.db`: tables books, progress, settings, bookmarks, listening, folders; WAL; `rate` column added to old files | db.py | done | `compare.py database`: every row and the schema stay; `a_scan_keeps_everything_from_the_listener` |
| F2 | JSON inside the database written the way Python writes it (books.tracks, chapters, overrides, audio; settings.value) | db.py | done | `json_looks_like_pythons`, `unknown_values_come_back_unchanged`, `compare.py settings` |
| F3 | Unknown tables, columns, settings and unknown keys in overrides/audio stay | new, asked for by dorki | done | `compare.py settings` with a later version's table, column, setting and keys; `a_scan_keeps_everything_from_the_listener` |
| F4 | A database that can't be read is reported and left alone | new, asked for by dorki | partial | `a_file_that_is_no_library_is_left_alone`, `an_unreadable_setting_is_kept_beside_the_new_one`, `unreadable_books_stay_as_they_are`; the window doesn't say so yet |
| F5 | `$XDG_CACHE_HOME/lectern/albums.json`: album tags of loose files | scanner.py | done | `compare.py settings` (nothing to do after the other version), `a_failed_write_leaves_the_old_file` |
| F6 | `$XDG_CACHE_HOME/lectern/covers/<sha1>.jpg\|png` covers from inside audio files | scanner.py _find_cover | done | `compare.py library` compares every image, `test_embedded_cover_comes_back` |
| F7 | `$XDG_CACHE_HOME/lectern/covers/<sha1>-<time>.jpg\|png\|webp` chosen and downloaded covers | covers.py save_to_cache | missing | |
| F8 | `$XDG_CACHE_HOME/lectern/thumbs/<sha1>.png` | ui/cover.py _thumbnail | missing | |
| F9 | `$XDG_STATE_HOME/lectern/jumps.log` | jumps.py write_log | missing | |
| F10 | `$XDG_DATA_HOME/lectern/airplay-pairings.json`, `owntone/` | airplay.py | missing | |
| F11 | Going back to Python after using Rust, and the other way round: nothing lost | new, asked for by dorki | done | `compare.py database`, `compare.py settings`: a scan by either version after the other finds nothing to do |

## Settings (key in the database, default)

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| S1 | skip_back 60, skip_forward 60, fine_skip 15 | db.py, dialogs.py | missing | |
| S2 | rewind_on_resume on, rewind_after_minutes 10, rewind_seconds 10 | app.py _maybe_rewind_on_resume | missing | |
| S3 | sleep_fade on, sleep_fade_seconds 30, sleep_rewind_seconds 30, sleep_rewind_whole off | sleeptimer.py | missing | |
| S4 | sleep_screen_off off, sleep_end_screen_off off | dialogs.py | missing | |
| S5 | sleep_last {duration, 30 min} | dialogs.py | missing | |
| S6 | cover_auto_fetch on, cover_auto_pick on, cover_embed off, cover_misses | app.py, dialogs.py | missing | |
| S7 | audio_global {boost, voice_clarity, night_mode, pitch, bass, treble, eq, eq_on}; the same per book | audiofx.py | missing | |
| S8 | view, sort, group, filter | ui/library.py | missing | |
| S9 | rate 1.0 (default for new books); the speed of each book | app.py set_rate | missing | |
| S10 | theme: system and ten palettes | themes.py | missing | |
| S11 | last_book, onboarded, scan_version, folder_ids, mounts, opened_from, shrunk (kept by the app itself) | app.py, scanner.py | missing | |
| S12 | window_size, window_maximized, background_playback on, background_hint_shown | window.py | missing | |
| S13 | skip_silence off | audiofx.py | missing | |

## Library scan

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| L1 | Finds .m4b .m4a .mp3 .ogg .oga .opus .flac; hidden files and folders skipped; natural order | scanner.py discover | done | `compare.py library`, `natural_sort` |
| L2 | Grouping into books: m4b/m4a alone, numbered parts, same album, disc subfolders, second book in a folder (`::`) | scanner.py group_files | done | `compare.py library` with `make_odd_library.py` |
| L3 | Tags, durations and chapters of MP3 (ID3 2.2-2.4, v1, Xing/LAME/VBRI) | metadata.py + mutagen | done | `compare.py library` with `make_odd_library.py`, `encodings_and_missing_marks`, `id3_chapters` |
| L4 | Tags, durations and chapters of MP4/M4B (Nero chpl, QuickTime chapter track) | metadata.py, mp4chapters.py | done | `compare.py library` with `make_odd_library.py` |
| L5 | Tags, durations and chapters of FLAC, Ogg Vorbis, Opus | metadata.py + mutagen | done | `compare.py library` with `make_odd_library.py` |
| L6 | Raw AAC, Ogg FLAC/Speex inside those endings | mutagen | partial | Ogg FLAC: `compare.py library`; Speex and raw AAC inside those endings have no length |
| L7 | Author, title, series, number, year, narrator from file and folder names | metadata.py parse_name, guess_from_path | done | `names`, `folders_above_give_author_and_series`, `compare.py library` |
| L8 | Chapters file beside a book (`<book>.chapters.txt`, `chapters.txt`) | metadata.py | done | `test_added_changed_and_removed`, `chapters_text` |
| L9 | “Chapter N” marks: credits named, rest renumbered | metadata.py name_credits | done | `credits_are_named_and_the_rest_renumbered` |
| L10 | Cover beside the book, cover inside the file, new or removed image noticed | metadata.py, scanner.py | done | `test_cover_beside_known_book.py` through `rust_scanner.py` |
| L11 | Unchanged books are not read again; full rescan; rescan after scan rules changed | scanner.py | partial | `test_chapters_file_rescan.py` through `rust_scanner.py`; the app doesn't start the full rescan yet |
| L12 | Moved and renamed books keep their place (file by file, between folders, renamed library folder) | scanner.py _settle_gone | done | `test_moved_books.py` through `rust_scanner.py` |
| L13 | Books on a drive that isn't there, unreadable folders, half-mounted folders: kept | scanner.py _held, _scan_root | done | `test_unmounted_subfolder.py`, `test_library_folders.py` through `rust_scanner.py` |
| L14 | Books opened from outside, on a stick, come back with their place | scanner.py open_book, _opened | done | `test_opened_from_a_stick.py`, `test_open_moved_book.py` through `rust_scanner.py` |
| L15 | Removed and missing books are hidden, not deleted, if the listener left something in them | db.py hide | done | `test_missing_books.py` through `rust_scanner.py` |
| L16 | Tags are read on two threads ahead of the database | scanner.py _build_ahead | done | four threads, results as with one: `compare.py library` |
| L17 | Library folders are watched (2.5 s after the last change, 5000 folders at most) | scanner.py LibraryWatcher | missing | |
| L18 | The loaded book follows a scan (moved files, new chapters, new cover) | app.py _on_scan_finished | missing | |
| L19 | Scan progress in the window | ui/library.py | missing | |

## Playback

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| P1 | One timeline over several files, exact seeking, gapless next file | player.py | missing | |
| P2 | Speed 0.5-3.0 with natural pitch | player.py set_rate | missing | |
| P3 | Previous / next chapter (restart after 3 s) | player.py | missing | |
| P4 | Skip silence | audiofx.py SilenceSkipper | missing | |
| P5 | Volume boost, voice clarity, night mode, limiter; basic chain without swh-plugins | audiofx.py EffectsChain | missing | |
| P6 | Pitch, bass, treble, six-band equalizer | audiofx.py | missing | |
| P7 | No pause between files with the pitch element | audiofx.py FreshStart | missing | |
| P8 | Goes back a little after a long pause | app.py | missing | |
| P9 | End of book: finished, message; plays from the start again | player.py, app.py | missing | |
| P10 | Jump catcher with Undo; Undo after a jump of 60 s or more | jumps.py, app.py jump_to | missing | |
| P11 | Error while playing: message, paused | player.py | missing | |
| P12 | No suspend while playing (logind inhibitor) | screen.py SleepInhibitor | missing | |

## Sleep timer and screen

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| T1 | Presets, custom time, end of chapter; counts only while playing; +5 min; ends with a pause | sleeptimer.py | missing | |
| T2 | Fade-out, rewind by seconds or the whole timer | sleeptimer.py | missing | |
| T3 | Timer button with countdown in the header bars | ui/widgets.py TimerIndicator | missing | |
| T4 | Sleep timer dialog with its options | ui/dialogs.py | missing | |
| T5 | Screen off: Hyprland, GNOME, KDE; keyboard light through UPower; back on with input | screen.py | missing | |

## Bookmarks and statistics

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| B1 | Add at the current place, note, edit, delete, jump to | ui/bookmarks.py, db.py | missing | |
| B2 | Listening time per day and book | app.py _account_listening | missing | |
| B3 | Stats dialog: today, week, streak, total, finished, two weeks chart, most listened | ui/dialogs.py StatsDialog | missing | |

## Desktop integration (MPRIS)

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| M1 | Name `org.mpris.MediaPlayer2.lectern`; Raise, Quit and the root properties | mpris.py | missing | |
| M2 | Play, Pause, PlayPause, Stop, Next, Previous, Seek, SetPosition | mpris.py | missing | |
| M3 | PlaybackStatus, Rate, Volume, Position, Metadata, Can…; change signals; Seeked | mpris.py | missing | |

## Window

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| W1 | Library: grid and list, Continue Listening, counts, empty pages | ui/library.py | missing | |
| W2 | Search, filter, sort, group | ui/library.py | missing | |
| W3 | Menu on a book tile (right click) | ui/library.py | missing | |
| W4 | Book page: cover, details, progress, chapters, bookmarks, menu | ui/detail.py | missing | |
| W5 | Now Playing: blurred cover, slider, times, chapter, skip and fine skip, lists of chapters and bookmarks | ui/nowplaying.py | missing | |
| W6 | Mini player | ui/nowplaying.py MiniPlayer | missing | |
| W7 | Speed button with presets and skip silence | ui/widgets.py SpeedButton | missing | |
| W8 | Audio button with all effects | ui/widgets.py AudioButton | missing | |
| W9 | Generated covers for books without one | ui/cover.py draw_placeholder | missing | |
| W10 | Adapts to the window: phone width, low, wide, very large | window.py, nowplaying.py | missing | |
| W11 | Preferences (Playback, Library) | ui/dialogs.py | missing | |
| W12 | Edit details; also write them into the files | ui/dialogs.py EditBookDialog, metadata.py write_tags | missing | |
| W13 | Find a cover online; cover from a file; put the cover into the files | ui/dialogs.py, metadata.py embed_cover | missing | |
| W14 | Missing covers are fetched by themselves (iTunes, Open Library, Google Books) | covers.py | missing | |
| W15 | Mark finished / unfinished, reset progress, open containing folder | window.py | missing | |
| W16 | Keyboard shortcuts window, About | window.py, app.py | missing | |
| W17 | Nothing is redrawn while hidden, or when nothing visible changed | ui/nowplaying.py on_screen, widgets.py move_bar | missing | |
| W18 | Themes recolour the window at once | themes.py | missing | |

## Keyboard

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| K1 | Space, ←, →, Shift+←, Shift+→, Esc (not while typing or in a dialog) | window.py _on_key | missing | |
| K2 | Ctrl+F search | window.py | missing | |
| K3 | Ctrl+D bookmark, Ctrl+Z undo jump | app.py | missing | |
| K4 | Ctrl+T sleep timer | app.py | missing | |
| K5 | Ctrl+B screen off | app.py | missing | |
| K6 | Ctrl+R / F5 rescan, Ctrl+Q quit | app.py | missing | |
| K7 | Ctrl+, preferences, Ctrl+? shortcuts | app.py | missing | |

## Playing on other devices

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| C1 | Media server on port 8765: random addresses, byte ranges, converted stream | cast.py MediaServer | missing | |
| C2 | Chromecast | cast.py CastSession | missing | |
| C3 | Roku (app channel and limited mode) | renderers.py RokuSession | missing | |
| C4 | DLNA / UPnP | renderers.py DlnaSession | missing | |
| C5 | AirPlay through OwnTone, pairing with a code | airplay.py | missing | |
| C6 | Finding devices, Play On menu, firewall help | cast.py CastManager, ui/widgets.py CastButton | missing | |
