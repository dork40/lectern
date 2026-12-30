"""Find books on disk, read their metadata into the database, watch for changes."""
import errno
import hashlib
import json
import logging
import os
import re
import threading
import unicodedata
from collections import Counter, deque
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from pathlib import Path

from gi.repository import Gio, GLib, GObject

from . import metadata
from .const import AUDIO_EXTS, CACHE_DIR, COVER_CACHE
from .db import REMOVED_ROOT, USER_COVER_SOURCES, Database
from .models import Chapter, Track
from .paths import IS_WINDOWS, inside, skip_dir
from .util import natural_key

log = logging.getLogger(__name__)

_disc_dir = re.compile(r"^(?:cd|dis[ck]|part|vol(?:ume)?)\s*[-_.]?\s*\d+\b.*$", re.I)


@dataclass
class Candidate:
    path: str
    kind: str                         # "file" | "folder"
    files: list = field(default_factory=list)
    root: str = ""
    exclusive_dir: bool = True        # folder holds only this book (for local cover lookup)
    chapters_file: str | None = None  # text file with the chapters of a single-file book
    images: dict | None = None        # metadata.images_in of its folder, if listed already

    @property
    def signature(self):
        """Changes when anything the book is built from does."""
        return signature(self.files + ([self.chapters_file] if self.chapters_file else []))

    def local_cover(self):
        """The image beside the book that is its cover, or None."""
        folder = os.path.dirname(self.files[0]) if self.kind == "file" else self.path.split("::")[0]
        stem = None if self.kind == "folder" else Path(self.path).stem
        return metadata.find_local_cover(folder, stem, self.exclusive_dir, self.images)


def _audio_in(directory, names):
    return sorted((n for n in names if os.path.splitext(n)[1].lower() in AUDIO_EXTS
                   and not n.startswith(".")), key=natural_key)


_numbered = re.compile(r"^\s*(?:\d{1,4}\b|\d{1,4}[-_.)]|(?:part|pt|chapter|chap|ch|track|disc|cd|side)"
                       r"\s*[-_.]?\s*\d+)", re.I)
_album_cache = {}       # (path, mtime_ns, size) -> casefolded album tag; saved between runs
_info_cache = {}        # same key -> FileInfo read while grouping, reused once by build_book
ALBUM_CACHE_PATH = CACHE_DIR / "albums.json"
_album_cache_dirty = False


def _file_key(path):
    try:
        st = os.stat(path)
    except OSError:
        return None
    return (path, st.st_mtime_ns, st.st_size)


def load_album_cache(path=None):
    """Load the album tags of loose files from the last run, so an unchanged library
    can be grouped on start without opening every file."""
    global _album_cache_dirty
    try:
        with open(path or ALBUM_CACHE_PATH, encoding="utf-8") as fh:
            rows = json.load(fh)
        for p, mtime, size, album in rows:
            _album_cache.setdefault((p, mtime, size), album)
    except (OSError, ValueError, TypeError):
        pass
    _album_cache_dirty = False


def save_album_cache(path=None, keep=None):
    """Write the album cache back (only entries for files seen this run if ``keep`` given)."""
    global _album_cache_dirty
    if not _album_cache_dirty:
        return
    rows = [[p, m, s, a] for (p, m, s), a in _album_cache.items() if keep is None or p in keep]
    dest = Path(path or ALBUM_CACHE_PATH)
    try:
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_suffix(".tmp")
        with open(tmp, "w", encoding="utf-8") as fh:
            json.dump(rows, fh)
        os.replace(tmp, dest)
        _album_cache_dirty = False
    except OSError as e:
        log.warning("cannot save album cache: %s", e)


def read_info(path):
    """metadata.read_file, reusing the read done by album_of earlier in this scan."""
    key = _file_key(path)
    info = _info_cache.pop(key, None) if key else None
    return info if info is not None else metadata.read_file(path)


def _is_standalone(path):
    return path.lower().endswith((".m4b", ".m4a"))


def looks_like_parts(paths):
    """True if file names look like the numbered parts of a single book."""
    stems = [Path(p).stem for p in paths]
    if all(_numbered.match(s) for s in stems):
        return True
    # "Dune 01", "Dune 02" / "Dune - Part 1", "Dune - Part 2"
    prefix = os.path.commonprefix([s.casefold() for s in stems])
    if len(prefix.strip(" -_.")) >= 3 and all(re.search(r"\d", s[len(prefix):]) for s in stems):
        return True
    return False


def album_of(path):
    global _album_cache_dirty
    key = _file_key(path)
    if key is None:
        return ""
    if key not in _album_cache:
        info = metadata.read_file(path)
        _info_cache[key] = info
        _album_cache[key] = (info.tags.get("album") or "").strip().casefold()
        _album_cache_dirty = True
    return _album_cache[key]


def _prefetch_albums(files):
    """Read the album tags of not-yet-cached files on a few threads (first scan of a
    folder of loose books); album_of then answers from the cache."""
    missing = [f for f in files if (k := _file_key(f)) is not None and k not in _album_cache]
    if SCAN_THREADS <= 1 or len(missing) < 2:
        return
    list(_pool().map(album_of, missing))


def group_files(files, album=album_of):
    """Split the audio files of one folder into books (lists of files).

    * .m4b/.m4a files are always books of their own
    * numbered names ("01 ...", "Part 2", "Dune 03") are the parts of one book
    * otherwise files sharing an album tag form one book; anything else is a
      single-file book (e.g. Author/Book One.mp3, Author/Book Two.mp3)
    """
    books = [[f] for f in files if _is_standalone(f)]
    rest = [f for f in files if not _is_standalone(f)]
    if len(rest) == 1 or (rest and looks_like_parts(rest)):
        return books + [rest]
    if album is album_of:
        _prefetch_albums(rest)
    by_album = {}
    for f in rest:
        by_album.setdefault(album(f), []).append(f)
    for key, group in by_album.items():
        if key and len(group) > 1:
            books.append(group)
        else:
            books.extend([f] for f in group)
    return books


def _within_reach(files):
    """Windows opens a path of 260 characters and more only if its setting for long paths is on. Without
    it such a book would be listed, but never play."""
    if not IS_WINDOWS:
        return files
    lost = [f for f in files if len(f) >= 260 and not os.path.exists(f)]
    for f in lost:
        log.warning("path too long for Windows (%d characters), see the README: %s", len(f), f)
    return [f for f in files if f not in lost] if lost else files


def discover(root, unreadable=None):
    """Walk ``root`` and return a Candidate per book (see group_files for the rules).

    CD1/Disc 2/... subfolders are merged into their parent folder's book. Folders that are there
    but can't be read are added to the list ``unreadable``.
    """
    root = str(root)
    out = []

    def failed(e):
        if IS_WINDOWS and len(e.filename or "") >= 248:
            log.warning("path too long for Windows (%d characters), see the README: %s", len(e.filename), e.filename)
        if e.errno not in (errno.ENOENT, errno.ENOTDIR) and unreadable is not None:
            log.warning("cannot read %s: %s", e.filename, e.strerror)
            unreadable.append(e.filename)

    for dirpath, dirnames, filenames in os.walk(root, onerror=failed, followlinks=False):
        dirnames[:] = sorted((d for d in dirnames if not skip_dir(d)), key=natural_key)
        audio = _audio_in(dirpath, filenames)
        beside, names = {dirpath: metadata.chapters_files(filenames)}, {dirpath: filenames}

        # Merge disc subfolders into this folder's book.
        disc_files = []
        for d in list(dirnames):
            if _disc_dir.match(d):
                sub = os.path.join(dirpath, d)
                try:
                    sub_names = os.listdir(sub)
                except OSError:
                    continue        # the walk gets there as well and reports it
                sub_audio = _audio_in(sub, sub_names)
                if sub_audio:
                    beside[sub], names[sub] = metadata.chapters_files(sub_names), sub_names
                    disc_files += _within_reach([os.path.join(sub, n) for n in sub_audio])
                    dirnames.remove(d)
        files = _within_reach([os.path.join(dirpath, n) for n in audio])
        if not files and not disc_files:
            continue

        groups = group_files(files) if files else []
        if disc_files:
            multi = [g for g in groups if len(g) > 1 or not _is_standalone(g[0])]
            if multi:
                multi[0].extend(disc_files)
            else:
                groups.append(disc_files)
        is_root = os.path.normpath(dirpath) == os.path.normpath(root)
        alone = len(groups) == 1 and not is_root
        folder_groups = [g for g in groups if len(g) > 1]
        # one disc folder with a single file: the images are in there
        images = {d: metadata.images_in(d, names[d])
                  for d in {os.path.dirname(g[0]) if len(g) == 1 else dirpath for g in groups}}
        for g in groups:
            if len(g) == 1:
                exclusive = alone and not dirnames
                side = metadata.find_chapters_file(g[0], exclusive, beside[os.path.dirname(g[0])])
                out.append(Candidate(g[0], "file", g, root, exclusive_dir=exclusive, chapters_file=side,
                                     images=images[os.path.dirname(g[0])]))
            else:
                # A second multi-file book in the same folder needs a distinct identity.
                path = dirpath if g is folder_groups[0] else f"{dirpath}::{album_of(g[0]) or len(out)}"
                out.append(Candidate(path, "folder", g, root, exclusive_dir=alone, images=images[dirpath]))
    return out


def signature(files):
    h = hashlib.sha1()
    for f in files:
        try:
            st = os.stat(f)
        except OSError:
            continue
        h.update(f"{f}|{st.st_size}|{int(st.st_mtime)}\n".encode())
    return h.hexdigest()


def fingerprint(files):
    """Identity that survives renames/moves: the sizes of the audio files."""
    sizes = []
    for f in files:
        try:
            sizes.append(os.path.getsize(f))
        except OSError:
            pass
    return hashlib.sha1(",".join(map(str, sizes)).encode()).hexdigest()


def folder_id(path):
    """[inode, creation time in ns] of a folder: stays when it is renamed, differs for a copy, another
    drive or the empty folder a drive is mounted on. The time is 0 where it isn't recorded."""
    try:
        inode = os.stat(path).st_ino
        info = Gio.File.new_for_path(path).query_info("time::created,time::created-usec,time::created-nsec",
                                                      Gio.FileQueryInfoFlags.NONE, None)
    except (OSError, GLib.Error):
        return None
    created = info.get_attribute_uint64("time::created") * 10**9
    nsec = info.get_attribute_uint32("time::created-nsec") or info.get_attribute_uint32("time::created-usec") * 1000
    return [inode, created + nsec]


MOUNTINFO = "/proc/self/mountinfo"


def _mount_table():
    """(folder, file system type, device or address) of everything that is mounted now."""
    try:
        with open(MOUNTINFO, encoding="utf-8", errors="surrogateescape", newline="\n") as fh:
            lines = list(fh)
    except OSError:
        return
    for line in lines:
        fields, _, source = line.partition(" - ")
        kind, device = source.split(" ")[:2]
        if kind == "autofs":        # only waiting for the real one
            continue
        # spaces and the like are written as \040
        path, device = (re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), text)
                        for text in (fields.split(" ")[4], device))
        yield path, kind, device


def mounts_in(root):
    """The folders in ``root`` (or ``root`` itself) that a drive or network folder is mounted on now."""
    base, real = root.rstrip("/"), os.path.realpath(root).rstrip("/")
    return {base + path[len(real):] for path, _, _ in _mount_table() if path == real or path.startswith(real + "/")}


def drive_of(path):
    """[mount folder, name] of the drive or network folder ``path`` is on now, or None."""
    mount = kind = device = None
    for m, k, d in _mount_table():
        if _inside(path, m) and len(m) >= len(mount or ""):      # of two on one folder the later one is seen
            mount, kind, device = m, k, d
    if mount is None:
        return None
    if kind == "fuse.gvfsd-fuse" and path != mount:     # the file manager's network folders, all in one mount
        return [os.path.join(mount, path[len(mount):].strip("/").split("/")[0]), device]
    if device.startswith("/dev/"):      # sdb1 may be another stick tomorrow
        try:
            with os.scandir("/dev/disk/by-uuid") as ids:
                real = os.path.realpath(device)
                device = next((e.name for e in ids if os.path.realpath(e.path) == real), device)
        except OSError:
            pass
    return [mount, device]


def _drive_is_here(drive, path):
    if drive is None:       # not known: a drive's folder usually goes with it
        return os.path.isdir(os.path.dirname(path))
    return os.path.isdir(drive[0]) and drive_of(drive[0]) == drive


def _exists(path):
    """None if there is no telling, because of a read error."""
    try:
        os.stat(path)
        return True
    except (FileNotFoundError, NotADirectoryError):
        return False
    except OSError as e:
        log.warning("cannot read %s: %s", path, e)
        return None


def _readable(folder):
    try:
        with os.scandir(folder):
            return True
    except OSError as e:
        log.warning("cannot read library folder %s: %s", folder, e)
        return False


def _inside(path, folder):
    return path == folder or inside(path, folder)


def _same_ending(a, b):
    """How many of the last path components are equal."""
    n = 0
    for x, y in zip(reversed(a.split(os.sep)), reversed(b.split(os.sep))):
        if x != y:
            break
        n += 1
    return n


def _title_words(row):
    """The words of a book's title, or None if it only comes from the name of the file or folder."""
    path, title = row["path"].split("::")[0], row["title"] or ""
    guess = metadata.split_series_suffix(metadata.guess_from_path(path, row["root"] or "").get("title") or "")[0]
    if title in (guess, Path(path).stem, Path(path).name):
        return None
    return set(re.findall(r"\w+", title.casefold())) or None


def _other_title(old, new):
    """True if the titles in the files are those of two books, False if they may be the same one
    ("Winter", "Winter (Unabridged)"), None if there is no telling."""
    now = _title_words(new)
    own = set(re.findall(r"\w+", (json.loads(old["overrides"] or "{}").get("title") or "").casefold()))
    if now and own and (own <= now or now <= own):      # the listener had corrected it
        return False
    before = _title_words(old)
    if not now or not before:
        return None
    return not (before <= now or now <= before)


def _other_audio(old, new):
    """True if the audio can't be the same with other tags or in another format."""
    before = {(t["path"], t["duration"]) for t in json.loads(old["tracks"] or "[]")}
    if any((t.path, t.duration) in before for t in new["tracks"]):
        return False
    a, b = old["duration"] or 0, new["duration"] or 0
    return min(a, b) > 0 and abs(a - b) > 0.01 * max(a, b)


# Words that say nothing about which book it is.
_NO_NAME = set("""unknown untitled title album artist artists author authors various audio audiobook audiobooks book
    books new file copy recording download track tracks chapter chapters part parts disc disk volume edition unabridged
    abridged opening ending closing credits intro introduction prologue epilogue preface foreword kbps
    unbekannt horbuch kapitel teil ungekurzt gekurzt chapitre partie piste inconnu capitulo parte desconocido""".split())


def _name_words(text):
    """The words that tell a title or name from others: no numbers, accents, short or general words."""
    text = "".join(ch for ch in unicodedata.normalize("NFKD", text or "") if not unicodedata.combining(ch))
    words = [w for w in re.findall(r"[^\W_]+", text.casefold()) if w not in _NO_NAME and not re.search(r"\d", w)]
    return [w for w in words if len(w) > 3] or words


def _shared(a, b):
    """How many words of ``a`` are in ``b``, give or take a letter."""
    return sum(any(SequenceMatcher(None, x, y).ratio() >= 0.8 for y in b) for x in a)


def _may_be_same_name(a, b):
    """For two lists of _name_words: True unless they clearly name two things."""
    one, two = "".join(a), "".join(b)
    if one in two or two in one or bool(re.search("[a-z]", one)) != bool(re.search("[a-z]", two)):
        return True         # part of the other, or written in other letters
    a, b = sorted((a, b), key=len)
    return _shared(a, b) > len(a) / 2


def _another_book(old, new):
    """True only if it is clear that a different book was saved over the files of ``old`` (its row): the
    files say title and author, the title has nothing to do with the one before, and the length is another
    one too. Everything else may be the same book with other tags, another edition or another format."""
    a, b = old["duration"] or 0, new["duration"] or 0
    if not _other_audio(old, new) or abs(a - b) <= 0.05 * max(a, b):
        return False
    own = json.loads(old["overrides"] or "{}")
    if not _name_words(new["tagged"]["author"]) or not _name_words(own.get("author") or old["author"]):
        return False
    before = [w for w in map(_name_words, (old["title"], own.get("title"))) if w]
    now = [w for w in map(_name_words, new["tagged"]["titles"]) if w]
    if not before or not now or any(_may_be_same_name(x, y) for x in before for y in now):
        return False
    path, root = old["path"].split("::")[0], old["root"] or ""
    if _title_words(old) is None and len(before[0]) < 2:
        # called like the file: that may be anything, unless there were tags
        guess = metadata.guess_from_path(path, root)
        if all((old[k] or "") in ("", guess.get(k)) for k in ("author", "narrator", "series", "year")):
            return False
    names = os.path.relpath(path, root).split(os.sep) if root and _inside(path, root) else [os.path.basename(path)]
    # the file was called like the new title all along: the tags were wrong before
    return not any(_shared(w, _name_words(name)) == len(w) for w in now for name in names)


def _half_written(old, new):
    """True if the files are probably still being replaced: unreadable, or only some of them are others."""
    before = {(t["path"], t["duration"]) for t in json.loads(old["tracks"] or "[]")}
    return not new["duration"] or 0 < sum((t.path, t.duration) in before for t in new["tracks"]) < len(new["tracks"])


def cover_cache_path(book_path, ext=".jpg"):
    return str(COVER_CACHE / (hashlib.sha1(book_path.encode()).hexdigest() + ext))


def build_book(c: Candidate):
    """Read all tags for a candidate and return the dict stored by Database.upsert_book."""
    infos = [read_info(f) for f in c.files]
    _keep_first_cover(infos)
    guess = metadata.guess_from_path(c.path.split("::")[0], c.root)

    def tag(*keys):
        for k in keys:
            for i in infos:
                if i.tags.get(k):
                    return str(i.tags[k])
        return None

    if c.kind == "file":
        title = tag("title", "album")
        author = tag("artist", "albumartist")
    else:
        title = tag("album")
        author = tag("albumartist", "artist")
    tagged = {"titles": [title, tag("album")] if title else [], "author": author}
    title = title or guess.get("title") or Path(c.path).stem
    title, suffix_series, suffix_index = metadata.split_series_suffix(title)
    author = author or guess.get("author") or ""
    narrator = tag("narrator") or guess.get("narrator") or ""
    composer = tag("composer")
    if not narrator and composer and composer.casefold() != author.casefold():
        narrator = composer

    if c.kind == "file" and infos:
        # A chapters file beside the book wins over the tags (embedded MP3 marks can drift by
        # minutes); otherwise bare "Chapter N" marks get credits named and renumbered.
        fixed = metadata.read_chapters_file(c.chapters_file) if c.chapters_file else []
        if len(fixed) >= 2:
            infos[0].chapters = metadata.clean_chapters(fixed, infos[0].duration)
        else:
            infos[0].chapters = metadata.name_credits(infos[0].chapters, infos[0].duration)

    tracks, chapters, offset = [], [], 0.0
    for i in infos:
        stem = Path(i.path).stem
        track_title = i.tags.get("title")
        if not track_title or (c.kind == "folder" and track_title == title):
            track_title = metadata.clean_track_title(stem)
        tracks.append(Track(path=i.path, duration=i.duration, offset=offset, title=track_title))
        if len(i.chapters) > 1:
            for start, ch_title in i.chapters:
                chapters.append([ch_title, offset + start])
        else:
            chapters.append([track_title if c.kind == "folder" else (i.chapters[0][1] if i.chapters else title),
                             offset])
        offset += i.duration
    chapter_objs = []
    for idx, (ch_title, start) in enumerate(chapters):
        end = chapters[idx + 1][1] if idx + 1 < len(chapters) else offset
        if end - start > 0.05 or idx == len(chapters) - 1:
            chapter_objs.append(Chapter(title=ch_title, start=start, end=end))

    data = {
        "path": c.path, "root": c.root, "kind": c.kind, "title": title, "author": author,
        "narrator": narrator,
        "series": tag("series") or suffix_series or guess.get("series") or "",
        "series_index": tag("series_index") or suffix_index or guess.get("series_index") or "",
        "year": (tag("year") or guess.get("year") or "")[:4],
        "duration": offset, "tracks": tracks, "chapters": chapter_objs,
        "signature": c.signature,
        "fingerprint": fingerprint(c.files),
        "tagged": tagged,       # what the files themselves say, for _another_book
    }
    data.update(_find_cover(c, infos))
    for i in infos:
        i.cover = None
    return data


def _keep_first_cover(infos):
    """Only the first embedded cover is ever used; free the rest right away."""
    seen = False
    for i in infos:
        if i.cover is not None:
            if seen:
                i.cover = None
            seen = True


def _find_cover(c, infos):
    local = c.local_cover()
    if local:
        return {"cover_path": local, "cover_source": "local"}
    for i in infos:
        if not i.has_cover:
            continue
        found = i.cover if i.cover is not None else metadata.extract_cover(i.path)
        if found:
            data, mime = found
            dest = cover_cache_path(c.path, ".png" if mime == "image/png" else ".jpg")
            try:
                Path(dest).parent.mkdir(parents=True, exist_ok=True)
                with open(dest, "wb") as fh:
                    fh.write(data)
                return {"cover_path": dest, "cover_source": "embedded"}
            except OSError as e:
                log.warning("cannot cache cover: %s", e)
            break
    return {"cover_path": None, "cover_source": None}


SCAN_THREADS = 2   # 4 loses ~0.5 s per 1000 books on a warm SSD (GIL); 2 does not
_scan_pool = None


def _pool():
    """One small pool for the whole app; its threads idle between scans."""
    global _scan_pool
    if _scan_pool is None:
        _scan_pool = ThreadPoolExecutor(SCAN_THREADS, thread_name_prefix="lectern-scan")
    return _scan_pool


def _build_or_error(c):
    try:
        return build_book(c)
    except Exception as e:  # noqa: BLE001 - reported by the caller, per book
        return e


def _build_ahead(candidates, threads=SCAN_THREADS):
    """build_book for each candidate, in order, with up to ``threads`` reading at once.
    A failure comes back as the exception instead of stopping the rest."""
    if threads <= 1 or len(candidates) < 2:
        yield from map(_build_or_error, candidates)
        return
    pool, pending = _pool(), deque()
    for c in candidates:                   # bounded look-ahead keeps memory flat
        pending.append(pool.submit(_build_or_error, c))
        if len(pending) >= threads * 4:
            yield pending.popleft().result()
    while pending:
        yield pending.popleft().result()


OPENED_ROOT = ""   # root of books opened from a file manager, outside the library folders
OPENED_FROM = "opened_from"     # setting: {path: drive_of(path)} of these books
SHRUNK = "shrunk"               # setting: {book id: fingerprint} from before some of its files went
HALF_WRITTEN = "half_written"   # setting: {book id: [last played, its row]} from before its files were half replaced


def candidate_for(path, roots):
    """The Candidate (book) a file or folder opened from outside belongs to, or None."""
    path = os.path.realpath(path)
    root = next((r for r in roots if _inside(path, r)), None)
    if os.path.isdir(path):
        found = discover(path)
        for c in found:
            c.root = root or os.path.dirname(path)
        # a folder book itself, or the first book inside it
        return next((c for c in found if c.path == path), found[0] if found else None)
    if os.path.splitext(path)[1].lower() not in AUDIO_EXTS:
        return None
    directory = os.path.dirname(path)
    files = [os.path.join(directory, n) for n in _audio_in(directory, os.listdir(directory))]
    for group in group_files(files):
        if path in group:
            if len(group) == 1:
                alone = len(files) == 1
                return Candidate(path, "file", group, root or directory, exclusive_dir=alone,
                                 chapters_file=metadata.find_chapters_file(path, alone))
            return Candidate(directory, "folder", group, root or os.path.dirname(directory))
    return Candidate(path, "file", [path], root or directory, exclusive_dir=False)


def _files_gone(path, root, drives, mounts):
    """True if a book is no longer in its place, and not only because a drive isn't there."""
    place = path.split("::")[0]
    if _exists(place) is not False:
        return False
    if root == OPENED_ROOT:
        return _drive_is_here(drives.get(path), place)
    return os.path.isdir(root) and not any(_inside(place, m) and m not in mounts_in(m) for m in mounts)


def open_book(db, path):
    """The id of the book a file or folder opened from outside belongs to, imported if needed, or None."""
    roots = db.folders()
    c = candidate_for(path, roots)
    if c is None:
        return None
    books = db.all_books()
    # a disc folder, or the second book of a folder, is known under another path
    book = next((b for b in books if b.path == c.path), None)
    if book is None or not {t.path for t in book.tracks}.issuperset(c.files):
        book = next((b for b in books if {t.path for t in b.tracks}.issuperset(c.files)), book)
    if book:
        return _instead_of_a_gone_one(db, _changed_since(db, book, c), roots)
    data = build_book(c)
    outside = not any(inside(c.path, r) for r in roots)
    if outside:
        data["root"] = OPENED_ROOT
    book_id = db.upsert_book(data)      # a hidden one with this path is back now
    if outside:
        db.update_setting(OPENED_FROM, {c.path: drive_of(c.path)})
    return _instead_of_a_gone_one(db, book_id, roots)


def _changed_since(db, book, c):
    """The id of what is in the place of a known book now: a new one if a different book was saved over it
    and no scan has seen that yet. Books outside the library folders are read again here, no scan does it."""
    row = db.row(book.id)
    if book.path != c.path or row["signature"] == c.signature or any(
            t.path not in c.files and _exists(t.path) is not False for t in book.tracks):
        return book.id
    data = build_book(c)
    data["root"] = row["root"]
    old = _as_it_was(db, row)
    if _another_book(old, data):
        log.info("another book was saved over book %s", book.id)
        new_id = db.detach(old, data)
        db.update_setting(HALF_WRITTEN, {}, drop={str(book.id)})
        return new_id
    if row["root"] == OPENED_ROOT and not _half_written(old, data):
        db.upsert_book(data)
    return book.id


def _as_it_was(db, row):
    """The row of a book, with what was in its place before the files were half replaced, if they were
    and nobody has listened to it since."""
    last_played, noted = (db.get_setting(HALF_WRITTEN) or {}).get(str(row["id"]), (None, {}))
    return noted | {k: v for k, v in row.items() if k not in noted or k == "root"} \
        if noted.get("path") == row["path"] and last_played == db.last_played(row["id"]) else row


def _instead_of_a_gone_one(db, book_id, roots):
    """A book opened for the first time may be a known one that was moved or renamed since the last
    scan, or on a stick that is mounted under another name now. Returns the id of the one that stays."""
    books = db.fingerprints()
    path, fp = books[book_id]
    if book_id not in db.untouched().get(fp, ()):
        return book_id
    drives, mounts = db.get_setting(OPENED_FROM) or {}, db.get_setting("mounts") or []
    where = {i: r for r in (*roots, OPENED_ROOT, REMOVED_ROOT) for i, _ in db.known_books(r).values()}
    same = [i for i, (p, f) in books.items() if f == fp and i != book_id and i in where
            and (where[i] == REMOVED_ROOT or _files_gone(p, where[i], drives, mounts))]
    if not same:
        return book_id
    old_id = max(same, key=lambda i: _same_ending(path, books[i][0]))
    db.adopt(old_id, book_id)
    return old_id


class Scanner(GObject.Object):
    """Runs library scans on a worker thread and reports back on the main loop."""

    __gsignals__ = {
        "started": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "progress": (GObject.SignalFlags.RUN_FIRST, None, (int, int)),
        "finished": (GObject.SignalFlags.RUN_FIRST, None, (object,)),
    }

    def __init__(self, db):
        super().__init__()
        self.db = db
        self._thread = None
        self._again = False
        self._folder_ids = {}
        self._mounts = set()
        self._changed = {}      # {book id: (its row from before, what is there now)}, other audio in its place

    @property
    def running(self):
        return self._thread is not None and self._thread.is_alive()

    def scan(self, full=False):
        if self.running:
            self._again = True
            return
        self._again = False
        self.emit("started")
        self._thread = threading.Thread(target=self._run, args=(full,), daemon=True)
        self._thread.start()

    def _progress(self, done, total):
        # one main-loop callback per ~1% instead of one per book (an unchanged
        # 5000-book library otherwise queues 5000 idle callbacks in a few ms)
        step = max(1, total // 100)
        if done != total and done % step:
            return
        GLib.idle_add(lambda: (self.emit("progress", done, total), False)[1])

    def _run(self, full):
        stats = {"added": [], "updated": 0, "removed": 0, "errors": 0}
        try:
            load_album_cache()
            roots = self.db.folders()
            gone = self._opened(roots, stats)
            for stale in set(self.db.roots()) - set(roots) - {OPENED_ROOT}:
                stats["removed"] += self.db.hide_books(stale)
            self._seen = set()
            self._changed = {}
            ids = self.db.get_setting("folder_ids") or {}
            self._folder_ids = {r: i for r, i in ids.items() if r in roots}
            mounts = self.db.get_setting("mounts") or []
            self._mounts = {m for m in mounts if any(_inside(m, r) for r in roots)}
            for root in roots:
                gone |= self._scan_root(root, full, stats)
            if self._mounts != set(mounts):
                self.db.set_setting("mounts", sorted(self._mounts))
            if self._folder_ids != ids:
                self.db.set_setting("folder_ids", self._folder_ids)
            renamed = self._renamed(roots)
            self._part_swapped(gone, renamed, stats)
            self._settle_gone(gone, renamed, stats)
            self._forget_drives()
            noted = self.db.get_setting(HALF_WRITTEN)
            if noted:       # the id of a deleted book may be given to another one
                left = self.db.fingerprints()
                self.db.update_setting(HALF_WRITTEN, {}, drop={i for i in noted if int(i) not in left})
            save_album_cache(keep=self._seen)
        except Exception:  # noqa: BLE001
            log.exception("library scan failed")
            stats["errors"] += 1
        GLib.idle_add(self._done, stats)

    def _opened(self, roots, stats):
        """Books opened directly ("Open With") have no library folder. Returns {id: path} of those
        whose files are gone, deleted or on a drive that isn't there. They come back with their files."""
        drives = self.db.get_setting(OPENED_FROM) or {}
        shown = self.db.known_books(OPENED_ROOT)
        hidden = {path: v for path, v in self.db.known_books(REMOVED_ROOT).items()
                  if path in drives and not any(_inside(path, r) for r in roots)}
        files = {**self.db.files(OPENED_ROOT), **self.db.files(REMOVED_ROOT)}
        gone, notes = {}, {}
        for path, (book_id, _) in {**shown, **hidden}.items():
            place, drive = path.split("::")[0], drives.get(path)
            before, now = _drive_is_here(drive, place), drive_of(place)
            there = _exists(place)
            if there and any(map(_exists, files.get(path, ()))):
                notes[path] = now
            elif there and drive and not before:        # the empty folder the drive is mounted on
                there = False
            if there is False:
                notes[path] = drive
                if path in shown:
                    gone[book_id] = path
            elif there and path in hidden:
                self.db.show(book_id, OPENED_ROOT)
                stats["updated"] += 1
        self.db.update_setting(OPENED_FROM, notes)
        return gone

    def _forget_drives(self):
        noted = self.db.get_setting(OPENED_FROM)
        if noted:
            books = {**self.db.known_books(OPENED_ROOT), **self.db.known_books(REMOVED_ROOT)}
            self.db.update_setting(OPENED_FROM, {}, drop=set(noted) - set(books))

    def _scan_root(self, root, full, stats):
        """Import new and changed books; returns {id: path} of the books that are no longer there."""
        if not os.path.isdir(root):
            log.warning("library folder %s is not available; keeping its books", root)
            return {}
        unreadable = []
        for m in self._mounts:
            os.path.exists(os.path.join(m, "."))    # wakes a drive that is mounted on demand
        mounted = mounts_in(root)
        candidates = discover(root, unreadable)
        if not os.path.isdir(root):
            log.warning("library folder %s went away during the scan; keeping its books", root)
            return {}
        mounted_since = mounts_in(root)
        self._mounts |= mounted | mounted_since
        # not mounted all the time: the walk may have seen the empty folder below
        unmounted = {m for m in self._mounts if _inside(m, root)} - (mounted & mounted_since)
        known = self.db.known_books(root)
        if candidates:
            self._folder_ids[root] = folder_id(root)
        elif known and not (_readable(root) and self._folder_ids.get(root) == folder_id(root)):
            # an unreadable network folder, or the empty folder a drive is usually mounted on
            log.warning("library folder %s is empty and not the one seen before; keeping its books", root)
            return {}
        held = self._held(root, candidates, unmounted | set(unreadable))
        held_files = {f for files in held.values() for f in files}
        # a mount folder that isn't one any more and misses no book is an ordinary folder
        self._mounts -= {m for m in unmounted - mounted_since if not any(_inside(f, m) for f in held_files)}
        # part of a held book may still be there; it is neither a change nor a book of its own
        candidates = [c for c in candidates
                      if c.path not in held and (c.path in known or not held_files.issuperset(c.files))]
        seen = getattr(self, "_seen", None)
        if seen is not None:
            for c in candidates:
                seen.update(c.files)
            seen |= held_files
        covers = self.db.covers(root)
        hidden = self.db.known_books(REMOVED_ROOT)
        files = fingerprints = None
        found = set()
        total = len(candidates)
        todo = []
        for n, c in enumerate(candidates, 1):
            found.add(c.path)
            old = known.get(c.path)
            if old and self._cover_is_current(c, old[0], covers, stats) and not full and old[1] == c.signature:
                self._progress(n, total)
                continue
            todo.append((n, c, old))
        # Tag reads are mostly waiting on the disk (HDD/NFS), so a few threads read
        # ahead; the database is only touched here, in candidate order.
        for (n, c, old), result in zip(todo, _build_ahead([c for _, c, _ in todo])):
            try:
                if isinstance(result, BaseException):
                    raise result
                data = result
                before = old or hidden.get(c.path)
                if before:
                    if files is None:
                        files = {**self.db.files(REMOVED_ROOT), **self.db.files(root)}
                        fingerprints = self.db.fingerprints()
                    self._note_shrunk(before[0], fingerprints[before[0]][1], files[c.path], c.files)
                    if data["fingerprint"] != fingerprints[before[0]][1]:
                        self._changed[before[0]] = (self._note_half_written(before[0], data), data)
                book_id = self.db.upsert_book(data)
                if old:
                    stats["updated"] += 1
                else:
                    stats["added"].append(book_id)
            except Exception:  # noqa: BLE001
                log.exception("failed to import %s", c.path)
                stats["errors"] += 1
            self._progress(n, total)

        _info_cache.clear()     # only reuse reads within one scan
        return {i: path for path, (i, _) in known.items() if path not in found and path not in held}

    def _note_shrunk(self, book_id, fingerprint, before, now):
        """A file manager may move a book to another drive file by file, and a scan in between sees it
        shrink here and grow there. Keeps in mind what the whole book looked like."""
        noted = self.db.get_setting(SHRUNK) or {}
        if set(now) < set(before):
            if str(book_id) not in noted:
                self.db.update_setting(SHRUNK, {str(book_id): fingerprint})
        elif str(book_id) in noted and not set(now) <= set(before):
            self.db.update_setting(SHRUNK, {}, drop={str(book_id)})

    def _note_half_written(self, book_id, data):
        """A scan may see files that are still being copied over the old ones. Keeps in mind which book
        was there before. Returns the row of that one."""
        old = _as_it_was(self.db, self.db.row(book_id))
        if _half_written(old, data):
            noted = {k: old[k] for k in (*Database.SCANNED, "cover_path", "cover_source")}
            self.db.update_setting(HALF_WRITTEN, {str(book_id): [self.db.last_played(book_id), noted]})
        else:
            self.db.update_setting(HALF_WRITTEN, {}, drop={str(book_id)})
        return old

    def _held(self, root, candidates, away):
        """{path: files} of the known books with files that are missing only because a folder in
        ``away`` isn't mounted or can't be read. They stay as they are."""
        if not away:
            return {}
        there = {c.path: c.files for c in candidates}
        held = {path: files for path, files in self.db.files(root).items()
                if any(_inside(f, d) for f in set(files).difference(there.get(path, ())) for d in away)}
        if held:
            log.warning("%s not mounted or not readable; keeping %d books", ", ".join(sorted(away)), len(held))
        return held

    def _cover_is_current(self, c, book_id, covers, stats):
        """Look for a new or removed image beside a known book. False if the book has to be read
        again, because it may have a cover inside."""
        path, source = covers.get(book_id, (None, None))
        if source in USER_COVER_SOURCES:
            return True
        local = c.local_cover()
        if local and local != path:
            self.db.set_cover(book_id, local, "local")
            stats["updated"] += 1
        elif not local and source == "local":
            self.db.set_cover(book_id, None, None)
            return False
        return True

    def _renamed(self, roots):
        """Ids of the books in library folders that are now another library folder. A folder that is
        only missing (a drive that isn't plugged in) is not one of them, even if there is a copy."""
        there = [i for r, i in self._folder_ids.items() if i and i[1] and os.path.isdir(r)]
        return {book_id for r in roots if self._folder_ids.get(r) in there and not os.path.isdir(r)
                for book_id, _ in self.db.known_books(r).values()}

    def _part_swapped(self, gone, renamed, stats):
        """Other audio in the place of a known book is mostly the same book: converted, tagged or cut
        anew. It keeps everything then, and also when there is no telling. It is another book if

        * the old audio turned up in a new place in this scan, and what is here now was another book in
          the library before, or has another title and length
        * or it has another title and length, and was a book that somebody listened to before
        * or everything speaks for another book, see _another_book; the old audio may be nowhere then

        The old book is taken out of the place then; _settle_gone gives it the one its audio is in."""
        books = self.db.fingerprints()
        changed = {i: self._changed[i] for i in books if i in self._changed}    # last listened to first
        if not changed:
            return
        untouched = {i for found in self.db.untouched().values() for i in found}
        away = {i for i in {*gone, *renamed, *(i for i, _ in self.db.known_books(REMOVED_ROOT).values())}
                if i in books and i not in changed}
        added = [i for i in stats["added"] if i in untouched and i not in changed and i not in away]
        was = {**{i: books[i][1] for i in away}, **{i: old["fingerprint"] for i, (old, _) in changed.items()}}
        title = {i: _other_title(*pair) for i, pair in changed.items()}
        other = {i: title[i] and _other_audio(*pair) for i, pair in changed.items()}
        from_book = {i: {k for k, fp in was.items() if k != i and fp == new["fingerprint"]}
                     for i, (_, new) in changed.items()}
        swapped = [i for i in changed if other[i] or (from_book[i] and title[i] is not False)]
        while True:
            # one leaving may take the place from another
            free = Counter(books[i][1] for i in (*added, *swapped))
            free.subtract(was[i] for i in away)
            stay = set()
            for i in swapped:
                if free[was[i]] > 0:
                    free[was[i]] -= 1
                elif not (other[i] and any(k not in untouched and (k in away or k in swapped) for k in from_book[i])):
                    stay.add(i)
            if not stay:
                break
            swapped = [i for i in swapped if i not in stay]
        swapped += [i for i in changed if i not in swapped and _another_book(*changed[i])]
        # all of them first, so that every place is free when _settle_gone looks for them
        for i in swapped:
            new_id = self.db.detach(*changed[i])
            log.info("another book is in the place of book %s", i)
            stats["added"] = [a for a in stats["added"] if a != i] + [new_id]

    def _settle_gone(self, gone, renamed, stats):
        """Books whose files are no longer where they were: moved, or not there any more. Decided after
        every folder has been scanned, because a book may have moved from one to another. Books of
        renamed and removed library folders are looked for as well.

        A book that isn't found leaves the library, but what the listener left in it is kept: there
        is no telling a deleted book from one on a drive that nobody noted, or that was swapped."""
        books = self.db.fingerprints()
        waiting = renamed | {i for i, _ in self.db.known_books(REMOVED_ROOT).values()}
        shrunk = self.db.get_setting(SHRUNK) or {}
        # opened from the file manager in its new place while the scan was running
        gone = {i: p for i, p in gone.items() if books.get(i, (None,))[0] == p}
        if not gone and not waiting:
            return
        # the same audio in another place, not listened to or edited there yet
        away = waiting.union(gone)
        places = {fp: {i: p for i, p in found.items() if i not in away}
                  for fp, found in self.db.untouched().items()}
        missing = []
        for old_id in [i for i in books if i in gone] + [i for i in books if i in waiting and i not in gone]:
            path, fp = books[old_id]
            new = places.get(shrunk.get(str(old_id), ""))
            if new:
                del shrunk[str(old_id)]         # whole again
            else:
                new = places.get(fp)
            if not new:
                if old_id in gone:
                    missing.append(old_id)
                continue
            # of several copies the one that is called the same
            new_id = max(new, key=lambda i: (_same_ending(path, new[i]), i))
            del new[new_id]
            log.info("book %s moved; keeping its progress", old_id)
            self.db.adopt(old_id, new_id)
            if new_id in stats["added"]:
                stats["added"].remove(new_id)
            stats["updated"] += 1
        self.db.hide(missing)
        noted = self.db.get_setting(SHRUNK)
        if noted:
            left = self.db.fingerprints()
            self.db.update_setting(SHRUNK, {}, drop={i for i in noted if i not in shrunk or int(i) not in left})
        stats["removed"] += len(missing)

    def _done(self, stats):
        log.info("scan finished: %d added, %d updated, %d removed",
                 len(stats["added"]), stats["updated"], stats["removed"])
        self.emit("finished", stats)
        if self._again:
            self.scan()
        return False


class LibraryWatcher(GObject.Object):
    """Watches library folders and emits a debounced 'changed' signal: a Gio.FileMonitor per folder,
    on Windows one recursive watch per library folder (win/watch.py)."""

    __gsignals__ = {"changed": (GObject.SignalFlags.RUN_FIRST, None, ())}
    DEBOUNCE_MS = 2500
    MAX_DIRS = 5000

    def __init__(self):
        super().__init__()
        self._monitors = {}
        self._timeout = 0

    def watch(self, roots):
        for m in self._monitors.values():
            m.cancel()
        self._monitors.clear()
        log.debug("watching %s", roots)
        if IS_WINDOWS:
            self._watch_trees(roots)
            return
        for root in roots:
            for dirpath, dirnames, _ in os.walk(root):
                dirnames[:] = [d for d in dirnames if not skip_dir(d)]
                self._add(dirpath)
                if len(self._monitors) >= self.MAX_DIRS:
                    log.warning("not watching more than %d folders", self.MAX_DIRS)
                    return

    def _watch_trees(self, roots):
        from .util import idle
        from .win.watch import TreeWatch
        for root in roots:
            try:
                self._monitors[root] = TreeWatch(root, lambda path: idle(self._schedule, path))
            except OSError as e:
                log.warning("cannot watch %s: %s", root, e)

    def _add(self, path):
        try:
            mon = Gio.File.new_for_path(path).monitor_directory(Gio.FileMonitorFlags.WATCH_MOVES, None)
        except GLib.Error as e:
            log.debug("cannot watch %s: %s", path, e.message)
            return
        mon.connect("changed", self._on_changed)
        self._monitors[path] = mon

    def _on_changed(self, _mon, file, other, event):
        relevant = (Gio.FileMonitorEvent.CREATED, Gio.FileMonitorEvent.DELETED,
                    Gio.FileMonitorEvent.MOVED_IN, Gio.FileMonitorEvent.MOVED_OUT,
                    Gio.FileMonitorEvent.RENAMED, Gio.FileMonitorEvent.CHANGES_DONE_HINT)
        if event not in relevant:
            return
        name = file.get_basename() or ""
        log.debug("watch event %s on %s", event.value_nick, file.get_path())
        if name.startswith("."):
            return
        if event in (Gio.FileMonitorEvent.CREATED, Gio.FileMonitorEvent.MOVED_IN) and os.path.isdir(file.get_path() or ""):
            self._add(file.get_path())
        self._schedule()

    def _schedule(self, _path=None):
        if self._timeout:
            GLib.source_remove(self._timeout)
        self._timeout = GLib.timeout_add(self.DEBOUNCE_MS, self._fire)

    def _fire(self):
        self._timeout = 0
        log.info("library folders changed; rescanning")
        self.emit("changed")
        return False
