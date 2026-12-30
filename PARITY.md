# Lectern in Rust: what the Python version does, and what the Rust one does

Every feature, setting, shortcut, command-line option, media-key action and stored file of the Python
version (0.10.1 and what came after it, main at 6139396), taken from its code and tests.

- **done**: works like the Python version, and the test named beside it proves it
- **partial**: works, but something named in the row is still missing or not proven
- **missing**: not in the Rust version yet

`scripts/parity.py` counts the rows and checks that every test named here exists.

Not in the list: syncing with Smart AudioBook Player. The desktop app never had it, only Lectern for
Android does.


## Command line, start and stop

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| A1 | `lectern` opens the window; a second start brings the running window forward (application ID `io.github.dork40.Lectern`) | app.py | done | `second_start_and_command_line`: a second start shows the window of the first and ends |
| A2 | `lectern FILE\|FOLDER` / Open With (`%F`): plays the book it belongs to, imports it if needed, opens Now Playing; “Lectern can't play that file” | app.py do_open | done | `file_from_outside`, `test_open_moved_book.py` through `rust_scanner.py`; the message for other files isn't tested |
| A3 | GApplication options `--help`, `--gapplication-service`; nothing else on the command line | app.py main | done | `second_start_and_command_line` |
| A4 | SIGTERM, SIGINT, SIGHUP: save the place, then quit | app.py _on_signal | done | `signal_saves_the_place` (SIGTERM; the other two go the same way) |
| A5 | Last book is loaded, paused, at its place | app.py _restore_last_book | done | `plays_and_keeps_the_place` |
| A6 | Window closed while playing: keeps playing, one-time notification; opening again brings it back | app.py keep_playing_in_background | done | `closed_window_goes_on_playing` |
| A7 | Place saved every 3 s, on pause, seek while paused, book change and quit | app.py _autosave, save_progress | done | `plays_and_keeps_the_place` |
| A8 | `lectern.log` (1 MB, 3 old ones), `LECTERN_DEBUG` | log.py | done | `a_new_file_at_one_megabyte` |
| A9 | Test switches `LECTERN_NON_UNIQUE`, `LECTERN_AUDIO_SINK`, `LECTERN_SCREENSHOT`, `_VIEW`, `_DELAY`, `_FILTER`, `_QUERY`, `_FULLSCREEN` | window.py, player.py | done | `run_window_tests.sh`, `compare_look.sh` |
| A10 | Window size and maximized kept, except on tiling desktops | window.py _save_geometry | done | size: `closed_window_goes_on_playing`; maximized: `maximized_is_kept` |
| A11 | Start stops cleanly without a display | app.py do_shutdown | done | `without_a_display`: GTK's message and code 1 |

## Files that are read and written

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| F1 | `$XDG_DATA_HOME/lectern/library.db`: tables books, progress, settings, bookmarks, listening, folders; WAL; `rate` column added to old files | db.py | done | `compare.py database`: every row and the schema stay; `a_scan_keeps_everything_from_the_listener` |
| F2 | JSON inside the database written the way Python writes it (books.tracks, chapters, overrides, audio; settings.value) | db.py | done | `json_looks_like_pythons`, `unknown_values_come_back_unchanged`, `compare.py settings` |
| F3 | Unknown tables, columns, settings and unknown keys in overrides/audio stay | new, asked for by dorki | done | `compare.py settings` with a later version's table, column, setting and keys; `a_scan_keeps_everything_from_the_listener` |
| F4 | A database that can't be read is reported and left alone | new, asked for by dorki | done | `unreadable_library_is_reported_and_left_alone`, `a_file_that_is_no_library_is_left_alone`, `an_unreadable_setting_is_kept_beside_the_new_one`, `unreadable_books_stay_as_they_are` |
| F5 | `$XDG_CACHE_HOME/lectern/albums.json`: album tags of loose files | scanner.py | done | `compare.py settings` (nothing to do after the other version), `a_failed_write_leaves_the_old_file` |
| F6 | `$XDG_CACHE_HOME/lectern/covers/<sha1>.jpg\|png` covers from inside audio files | scanner.py _find_cover | done | `compare.py library` compares every image, `test_embedded_cover_comes_back` |
| F7 | `$XDG_CACHE_HOME/lectern/covers/<sha1>-<time>.jpg\|png\|webp` chosen and downloaded covers | covers.py save_to_cache | done | `missing_covers_are_fetched`, `a_chosen_cover_replaces_the_one_before`, `details_and_cover` |
| F8 | `$XDG_CACHE_HOME/lectern/thumbs/<sha1>.png` | ui/cover.py _thumbnail | done | `compare_thumbs.py`: same names and pixels, and Rust uses those Python made |
| F9 | `$XDG_STATE_HOME/lectern/jumps.log` | jumps.py write_log | done | `log_stays_small` |
| F10 | `$XDG_DATA_HOME/lectern/airplay-pairings.json`, `owntone/` | airplay.py | done | `compare_pairings.py`: both versions pair, read each other's file and give OwnTone the same settings; `pairings_keep_what_they_dont_know` |
| F11 | Going back to Python after using Rust, and the other way round: nothing lost | new, asked for by dorki | done | `compare.py database`, `compare.py settings`: a scan by either version after the other finds nothing to do |

## Settings (key in the database, default)

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| S1 | skip_back 60, skip_forward 60, fine_skip 15 | db.py, dialogs.py | done | `keyboard`, `settings_from_the_dialogs` |
| S2 | rewind_on_resume on, rewind_after_minutes 10, rewind_seconds 10 | app.py _maybe_rewind_on_resume | done | `goes_back_after_a_long_break` |
| S3 | sleep_fade on, sleep_fade_seconds 30, sleep_rewind_seconds 30, sleep_rewind_whole off | sleeptimer.py | done | `sleep_timer_ends_with_pause_and_rewind`, `fades_smoothly`, `where_it_stops` |
| S4 | sleep_screen_off off, sleep_end_screen_off off | dialogs.py | done | `screen_off_on_gnome` at the end of the sleep timer; with stand-ins for the desktop, not on a real screen |
| S5 | sleep_last {duration, 30 min} | dialogs.py | done | `settings_from_the_dialogs` |
| S6 | cover_auto_fetch on, cover_auto_pick on, cover_embed off, cover_misses | app.py, dialogs.py | done | `missing_covers_are_fetched`, `find_cover_and_embed_it` |
| S7 | audio_global {boost, voice_clarity, night_mode, pitch, bass, treble, eq, eq_on}; the same per book | audiofx.py | done | `speed_and_effects_per_book`, `settings_come_back_with_unknown_keys` |
| S8 | view, sort, group, filter | ui/library.py | done | `search_filter_and_views` |
| S9 | rate 1.0 (default for new books); the speed of each book | app.py set_rate | done | `speed_and_effects_per_book` |
| S10 | theme: system and ten palettes | themes.py | done | `settings_from_the_dialogs` |
| S11 | last_book, onboarded, scan_version, folder_ids, mounts, opened_from, shrunk (kept by the app itself) | app.py, scanner.py | done | `plays_and_keeps_the_place`, `compare.py settings`, `test_library_folders.py` through `rust_scanner.py` |
| S12 | window_size, window_maximized, background_playback on, background_hint_shown | window.py | done | `closed_window_goes_on_playing`, `maximized_is_kept` |
| S13 | skip_silence off | audiofx.py | done | `speed_and_skip_silence_button`, `long_pauses_get_shorter_only_when_wanted` |

## Library scan

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| L1 | Finds .m4b .m4a .mp3 .ogg .oga .opus .flac; hidden files and folders skipped; natural order | scanner.py discover | done | `compare.py library`, `natural_sort` |
| L2 | Grouping into books: m4b/m4a alone, numbered parts, same album, disc subfolders, second book in a folder (`::`) | scanner.py group_files | done | `compare.py library` with `make_odd_library.py` |
| L3 | Tags, durations and chapters of MP3 (ID3 2.2-2.4, v1, Xing/LAME/VBRI) | metadata.py + mutagen | done | `compare.py library` with `make_odd_library.py`, `encodings_and_missing_marks`, `id3_chapters` |
| L4 | Tags, durations and chapters of MP4/M4B (Nero chpl, QuickTime chapter track) | metadata.py, mp4chapters.py | done | `compare.py library` with `make_odd_library.py` |
| L5 | Tags, durations and chapters of FLAC, Ogg Vorbis, Opus | metadata.py + mutagen | done | `compare.py library` with `make_odd_library.py` |
| L6 | Raw AAC, Ogg FLAC/Speex inside those endings | mutagen | done | `compare.py library` with `make_odd_library.py`: Ogg FLAC, Speex, and raw AAC, which has no length in either version. Not read: raw AAC in the old ADIF form |
| L7 | Author, title, series, number, year, narrator from file and folder names | metadata.py parse_name, guess_from_path | done | `names`, `folders_above_give_author_and_series`, `compare.py library` |
| L8 | Chapters file beside a book (`<book>.chapters.txt`, `chapters.txt`) | metadata.py | done | `test_added_changed_and_removed`, `chapters_text` |
| L9 | “Chapter N” marks: credits named, rest renumbered | metadata.py name_credits | done | `credits_are_named_and_the_rest_renumbered` |
| L10 | Cover beside the book, cover inside the file, new or removed image noticed | metadata.py, scanner.py | done | `test_cover_beside_known_book.py` through `rust_scanner.py` |
| L11 | Unchanged books are not read again; full rescan; rescan after scan rules changed | scanner.py | done | unchanged: `test_chapters_file_rescan.py` through `rust_scanner.py`; full: `details_and_cover`; new rules: `reads_again_after_new_rules` |
| L12 | Moved and renamed books keep their place (file by file, between folders, renamed library folder) | scanner.py _settle_gone | done | `test_moved_books.py` through `rust_scanner.py` |
| L13 | Books on a drive that isn't there, unreadable folders, half-mounted folders: kept | scanner.py _held, _scan_root | done | `test_unmounted_subfolder.py`, `test_library_folders.py` through `rust_scanner.py` |
| L14 | Books opened from outside, on a stick, come back with their place | scanner.py open_book, _opened | done | `test_opened_from_a_stick.py`, `test_open_moved_book.py` through `rust_scanner.py` |
| L15 | Removed and missing books are hidden, not deleted, if the listener left something in them | db.py hide | done | `test_missing_books.py` through `rust_scanner.py` |
| L16 | Tags are read on two threads ahead of the database | scanner.py _build_ahead | done | four threads, results as with one: `compare.py library` |
| L17 | Library folders are watched (2.5 s after the last change, 5000 folders at most) | scanner.py LibraryWatcher | done | `new_book_appears_by_itself` |
| L18 | The loaded book follows a scan (moved files, new chapters, new cover) | app.py _on_scan_finished | done | `moved_book_is_followed`, `loaded_book_follows_its_files` |
| L19 | Scan progress in the window | ui/library.py | done | `progress_of_a_scan` |
| L20 | Two books that swap names or places keep their own places; a book that gets the name of an old one doesn't get its place | scanner.py _part_swapped, db.py detach | done | `test_another_book_in_its_place.py` through `rust_scanner.py`, `the_old_book_steps_aside_whole_or_not_at_all` |
| L21 | A different book saved over an old one's file starts from the beginning, also when it is scanned half copied or opened before a scan; the old place stays hidden and comes back with its file | scanner.py _another_book, _half_written, _changed_since | done | `test_overwritten_book.py` through `rust_scanner.py`, `another_book_over_the_loaded_one`, `compare.py same-book` |

## Playback

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| P1 | One timeline over several files, exact seeking, gapless next file | player.py | done | `goes_on_with_the_next_file`, `plays_and_keeps_the_place` |
| P2 | Speed 0.5-3.0 with natural pitch | player.py set_rate | done | `speed_and_effects_per_book` |
| P3 | Previous / next chapter (restart after 3 s) | player.py | done | `chapters_and_undo` |
| P4 | Skip silence | audiofx.py SilenceSkipper | done | `long_pauses_get_shorter_only_when_wanted` (as long as from the Python version) |
| P5 | Volume boost, voice clarity, night mode, limiter; basic chain without swh-plugins | audiofx.py EffectsChain | done | `boost_is_louder_without_clipping` (both chains), `night_mode_lifts_quiet_and_holds_through_silence`, `effects_change_the_sound_as_in_the_python_version` |
| P6 | Pitch, bass, treble, six-band equalizer | audiofx.py | done | `pitch_and_equalizer`, `effects_change_the_sound_as_in_the_python_version` |
| P7 | No pause between files with the pitch element | audiofx.py FreshStart | done | `goes_on_with_the_next_file` compares time and place |
| P8 | Goes back a little after a long pause | app.py | done | `goes_back_after_a_long_break` |
| P9 | End of book: finished, message; plays from the start again | player.py, app.py | done | `finished_book` |
| P10 | Jump catcher with Undo; Undo after a jump of 60 s or more | jumps.py, app.py jump_to | done | `finds_jumps_nobody_asked_for`, `chapters_and_undo` |
| P11 | Error while playing: message, paused | player.py | done | `missing_file_can_be_played_later` |
| P12 | No suspend while playing (logind inhibitor) | screen.py SleepInhibitor | done | `no_suspend_while_playing` with a stand-in for logind |

## Sleep timer and screen

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| T1 | Presets, custom time, end of chapter; counts only while playing; +5 min; ends with a pause | sleeptimer.py | done | `counts_down_only_while_playing`, `sleep_timer_ends_with_pause_and_rewind`, `pause_ends_the_sleep_timer` |
| T2 | Fade-out, rewind by seconds or the whole timer | sleeptimer.py | done | `fades_smoothly`, `where_it_stops`, `sleep_timer_ends_with_pause_and_rewind` |
| T3 | Timer button with countdown in the header bars | ui/widgets.py TimerIndicator | done | `pause_ends_the_sleep_timer` |
| T4 | Sleep timer dialog with its options | ui/dialogs.py | done | `settings_from_the_dialogs`, `compare_look.sh` |
| T5 | Screen off: Hyprland, GNOME, KDE; keyboard light through UPower; back on with input | screen.py | done | with stand-ins for the desktops and UPower: `screen_off_on_hyprland`, `screen_off_on_hyprland_with_lua`, `screen_off_on_gnome`, `screen_off_on_plasma`; not on a real screen |

## Bookmarks and statistics

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| B1 | Add at the current place, note, edit, delete, jump to | ui/bookmarks.py, db.py | done | `bookmarks_in_the_window` |
| B2 | Listening time per day and book | app.py _account_listening | done | `plays_and_keeps_the_place` |
| B3 | Stats dialog: today, week, streak, total, finished, two weeks chart, most listened | ui/dialogs.py StatsDialog | done | `compare_look.sh`, `streaks`, `last_days_zero_filled_oldest_first` |

## Desktop integration (MPRIS)

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| M1 | Name `org.mpris.MediaPlayer2.lectern`; Raise, Quit and the root properties | mpris.py | done | `second_start_and_command_line` |
| M2 | Play, Pause, PlayPause, Stop, Next, Previous, Seek, SetPosition | mpris.py | done | `media_keys` |
| M3 | PlaybackStatus, Rate, Volume, Position, Metadata, Can…; change signals; Seeked | mpris.py | done | `media_keys` |
| M4 | A replaced cover gets a new address in the player display, also after a restart (`$XDG_CACHE_HOME/lectern/art/`) | mpris.py _art_url | done | `a_replaced_cover_gets_an_address_of_its_own` |

## Window

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| W1 | Library: grid and list, Continue Listening, counts, empty pages | ui/library.py | done | `compare_look.sh`, `search_filter_and_views`, `continue_card_plays_and_pauses` |
| W2 | Search, filter, sort, group | ui/library.py | done | `search_filter_and_views`, `sorting`, `groups_in_series_order` |
| W3 | Menu on a book tile (right click) | ui/library.py | done | `menu_on_a_tile` |
| W4 | Book page: cover, details, progress, chapters, bookmarks, menu | ui/detail.py | done | `book_page_and_menu_actions`, `compare_look.sh`, `find_cover_and_embed_it` |
| W5 | Now Playing: blurred cover, slider, times, chapter, skip and fine skip, lists of chapters and bookmarks | ui/nowplaying.py | done | `compare_look.sh`, `plays_on_a_chromecast` for Play On |
| W6 | Mini player | ui/nowplaying.py MiniPlayer | done | `compare_look.sh`, `settings_from_the_dialogs` |
| W7 | Speed button with presets and skip silence | ui/widgets.py SpeedButton | done | `speed_and_skip_silence_button` |
| W8 | Audio button with all effects | ui/widgets.py AudioButton | done | `effects_button` |
| W9 | Generated covers for books without one | ui/cover.py draw_placeholder | done | `compare_look.sh`, `same_colours_as_python` |
| W10 | Adapts to the window: phone width, low, wide, very large | window.py, nowplaying.py | done | `fits_narrow_and_low_windows`, `compare_look.sh` |
| W11 | Preferences (Playback, Library) | ui/dialogs.py | done | `settings_from_the_dialogs`, `compare_look.sh` |
| W12 | Edit details; also write them into the files | ui/dialogs.py EditBookDialog, metadata.py write_tags | done | `details_and_cover`, `details_into_the_files`, `compare_tags.py` |
| W13 | Find a cover online; cover from a file; put the cover into the files | ui/dialogs.py, metadata.py embed_cover | done | `find_cover_and_embed_it`, `details_and_cover`, `compare_tags.py` |
| W14 | Missing covers are fetched by themselves (iTunes, Open Library, Google Books) | covers.py | done | `missing_covers_are_fetched`, `compare_covers.py` |
| W15 | Mark finished / unfinished, reset progress, open containing folder | window.py | done | `book_page_and_menu_actions`, `opens_the_folder` |
| W16 | Keyboard shortcuts window, About | window.py, app.py | done | `keyboard` opens both |
| W17 | Nothing is redrawn while hidden, or when nothing visible changed | ui/nowplaying.py on_screen, widgets.py move_bar | done | `nothing_is_drawn_when_nothing_changes` |
| W18 | Themes recolour the window at once | themes.py | done | `settings_from_the_dialogs` |
| W19 | A cover replaced by another one with the same name shows without a restart | app.py _look_at_covers, ui/cover.py | done | `replaced_cover_shows_everywhere` |
| W20 | Lectern's own icons, whatever the icon theme lacks | app.py add_search_path | done | `icons_are_found`, `icons_are_found_in_the_preview` |

## Keyboard

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| K1 | Space, ←, →, Shift+←, Shift+→, Esc (not while typing or in a dialog) | window.py _on_key | done | `keyboard`; Esc also works while the slider has the focus |
| K2 | Ctrl+F search | window.py | done | `keyboard` |
| K3 | Ctrl+D bookmark, Ctrl+Z undo jump | app.py | done | `keyboard`, `chapters_and_undo`, `bookmarks_in_the_window` |
| K4 | Ctrl+T sleep timer | app.py | done | `keyboard` |
| K5 | Ctrl+B screen off | app.py | done | the key: `keyboard`; what it does: `screen_off_on_hyprland` and the others in T5 |
| K6 | Ctrl+R / F5 rescan, Ctrl+Q quit | app.py | done | `keyboard` |
| K7 | Ctrl+, preferences, Ctrl+? shortcuts | app.py | done | `keyboard` |

## Playing on other devices

| | What | Python | Rust | Proof, or what is missing |
|---|---|---|---|---|
| C1 | Media server on port 8765: random addresses, byte ranges, converted stream | cast.py MediaServer | done | `only_what_is_offered_and_only_while_it_is`, `ranges`; `plays_on_a_roku` measures the converted stream |
| C2 | Chromecast | cast.py CastSession | done | against a stand-in: `plays_on_a_chromecast`, `chromecast_goes_through_the_files`; not tried on a real one. Another speed than 1.0× comes as a converted stream (rust_cast can't set it) |
| C3 | Roku (app channel and limited mode) | renderers.py RokuSession | done | against a stand-in: `plays_on_a_roku`, `plays_on_a_limited_roku`; not tried on a real one |
| C4 | DLNA / UPnP | renderers.py DlnaSession | done | against a stand-in: `plays_on_dlna`; not tried on a real one |
| C5 | AirPlay through OwnTone, pairing with a code | airplay.py | done | against stand-ins for the TV and OwnTone: `plays_over_airplay`, `compare_pairings.py` (also with pyatv's simulated TV); not tried with a real OwnTone and TV |
| C6 | Finding devices, Play On menu, firewall help | cast.py CastManager, ui/widgets.py CastButton | done | `plays_on_dlna`, `plays_on_a_chromecast` find the stand-ins by mDNS and SSDP; `device_that_cannot_reach_us`, `a_rule_for_this_network_only` |
| C7 | A replaced or newly chosen cover reaches the device | cast.py register, airplay.py _cover | done | against stand-ins: `plays_over_airplay`, `only_what_is_offered_and_only_while_it_is` |

## Trying it beside the installed Lectern

`scripts/preview.py start` copies the library data and opens the Rust version as "Lectern Preview", with its own
application ID and folders; `scripts/preview.py remove` deletes all of it again. The original data is only read, and this
build can't change audio files. `tests/rust/try_preview.py` compares every file before and after.

## Measured

`tests/rust/measure.py`, 28 December 2026: 401 made-up books in 2,383 files from `make_library.py`, AMD Ryzen 7 7735HS,
own X server with software drawing, no sound card in use. Middle of 7 starts, 60 s for CPU; both versions in turns,
two rounds each. Measured again at the end of round 2, with casting and covers built in.

| | Python | Rust | Rust in round 1, without casting and online covers |
|---|---|---|---|
| Start until the window is there | 0.72 and 0.72 s | 0.26 and 0.26 s | 0.25 and 0.26 s |
| Start with its files not in memory | 0.89 and 0.88 s | 0.35 and 0.35 s | 0.33 and 0.34 s |
| First scan | 0.79 and 0.80 s | 0.33 and 0.31 s | 0.31 and 0.32 s |
| Scan without changes | 36 and 37 ms | 15 and 14 ms | 14 and 13 ms |
| CPU while nothing plays | 0.02 % of one core | 0.03 and 0.02 % | 0.02 and 0 % |
| CPU while playing | 0.80 and 0.83 % | 0.73 and 0.75 % | 0.62 and 0.63 % |
| Memory (PSS) while nothing plays | 199 MB | 170 MB | 168 and 167 MB |
| Size of the program | | 8.9 MB | 4.4 MB |

The made-up files are short, so a first scan of real books takes longer in both.

## Looks

`tests/rust/compare_look.sh` takes six pictures in four window sizes with both versions. They are the same to the pixel,
except for a few pixels of the blurred background of Now Playing that differ by 1 of 255.

That was the normal build only. The preview has another application ID, so GTK looked for Lectern's own icons in another
place and drew broken ones; no picture of the preview had been taken. Tests look every icon up for both IDs now.

In round 1 Preferences at 380x700 was sometimes an empty page in these pictures, in both versions. That came from taking
them: GTK's Broadway display draws a single frame as long as no browser is connected, and a dialog in a window this narrow
is shown only with the second one. On an X server, where frames go on, the page was complete in 80 of 80 tries with a
dialog of the same kind and in 8 of 8 with Lectern (4 with each version). Neither version had to be changed; the
pictures are taken on an X server now (`LECTERN_ON_X=1 scripts/screenshots.sh`).
