"""Write the licences of everything in the bundle next to it. Run inside MSYS2 after PyInstaller.

Every file that came from an MSYS2 package is traced back to that package; its licence texts are
copied and its exact version and source address are listed.
Usage: notices.py dist/Lectern build/windows/ffmpeg
"""
import hashlib
import importlib.metadata
import os
import re
import shutil
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

bundle, ffmpeg = Path(sys.argv[1]), Path(sys.argv[2])
prefix = Path(os.environ["MINGW_PREFIX_WIN"])
out = bundle / "licenses"
shutil.rmtree(out, ignore_errors=True)
out.mkdir()


def run(*args):
    return subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace").stdout


owners = {}         # file name -> [(package, path)]
for line in run("pacman", "-Ql").splitlines():
    pkg, _, path = line.partition(" ")
    if not path.endswith("/") and path.startswith("/ucrt64/"):
        owners.setdefault(path.rsplit("/", 1)[1].casefold(), []).append((pkg, path[len("/ucrt64/"):]))


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).digest()


def fetch(url):
    with urllib.request.urlopen(url, timeout=60) as r:
        return r.read()


# packages that come without a licence file and whose text names the authors
UPSTREAM = {"libvorbis": "https://raw.githubusercontent.com/xiph/vorbis/v1.3.7/COPYING",
            "libtheora": "https://raw.githubusercontent.com/xiph/theora/v1.2.0/COPYING"}


OLD_NAMES = {"LGPL2": "LGPL-2.0-or-later", "LGPL2.1": "LGPL-2.1-or-later", "LGPL3": "LGPL-3.0-or-later",
             "GPL2": "GPL-2.0-or-later", "GPL3": "GPL-3.0-or-later"}


def standard_text(name, licences):
    """The licence text from SPDX, for packages that only name it."""
    done = False
    if licences.strip() == "LGPL":
        licences = "LGPL2"
    ids = set(re.findall(r"[A-Za-z][A-Za-z0-9.+-]*\d[A-Za-z0-9.+-]*|MIT|ISC|Zlib", licences.replace("spdx:", "")))
    for i in sorted(ids):
        plain = OLD_NAMES.get(i.removesuffix("+"), i.removesuffix("+"))
        try:
            text = fetch(f"https://raw.githubusercontent.com/spdx/license-list-data/main/text/{plain}.txt")
        except urllib.error.HTTPError:
            print(f"{name}: no standard text for {i!r}")
            continue
        (out / name).mkdir(exist_ok=True)
        (out / name / f"{plain}.txt").write_bytes(text)
        done = True
    return done


small_ffmpeg = {f.name.casefold() for f in (ffmpeg / "bin").glob("*.dll")}
packages, unknown, bare = {}, [], []
for f in sorted(p for p in bundle.rglob("*") if p.is_file() and out not in p.parents):
    if f.name.casefold() in small_ffmpeg or f == bundle / "Lectern.exe":
        continue
    found = owners.get(f.name.casefold(), [])
    exact = [pkg for pkg, rel in found if (prefix / rel).is_file() and (prefix / rel).stat().st_size == f.stat().st_size
             and digest(prefix / rel) == digest(f)]
    if exact:
        packages.setdefault(exact[0], []).append(f)
    elif f.suffix.lower() in (".dll", ".pyd", ".exe"):
        if found:
            packages.setdefault(found[0][0], []).append(f)
        else:
            unknown.append(str(f.relative_to(bundle)))
packages.setdefault(next(p for p, _ in owners["python.exe"]), [])     # its library sits inside Lectern.exe

def copy_dist(dist, name):
    copied = False
    for f in dist.files or []:
        if re.search(r"licen[cs]e|copying|notice", f.name, re.I) and Path(dist.locate_file(f)).is_file():
            (out / name).mkdir(exist_ok=True)
            shutil.copy(dist.locate_file(f), out / name / f.name)
            copied = True
    return copied


rows = []
for pkg in sorted(packages):
    text = run("pacman", "-Qi", pkg)
    field = lambda n: (re.search(rf"^{n}\s*: (.*(?:\n\s{{10,}}.*)*)", text, re.M) or ["", ""])[1]  # noqa: E731
    base = re.sub(r"^mingw-w64-ucrt-x86_64-", "", pkg)
    rows.append((base, field("Version"), " ".join(field("Licenses").split()), field("URL"),
                 f"https://packages.msys2.org/package/{pkg}"))
    copied = False
    for line in run("pacman", "-Ql", pkg).splitlines():
        rel = line.partition(" ")[2]
        if "/share/licenses/" in rel and not rel.endswith("/"):
            src = prefix / rel[len("/ucrt64/"):]
            if src.is_file():
                (out / base).mkdir(exist_ok=True)
                shutil.copy(src, out / base / src.name)
                copied = True
    if not copied and base.startswith("python-"):
        try:
            copied = copy_dist(importlib.metadata.distribution(base.removeprefix("python-")), base)
        except importlib.metadata.PackageNotFoundError:
            pass
    if not copied and base in UPSTREAM:
        (out / base).mkdir(exist_ok=True)
        (out / base / "COPYING").write_bytes(fetch(UPSTREAM[base]))
        copied = True
    if not copied and not standard_text(base, rows[-1][2]):
        bare.append(f"{base} ({rows[-1][2]}): " + ", ".join(str(f.relative_to(bundle)) for f in packages[pkg][:5]))

for name in ("pychromecast", "casttube", "zeroconf", "protobuf", "requests", "urllib3", "idna", "certifi",
             "charset-normalizer", "ifaddr", "mutagen", "PyGObject", "pycairo"):
    try:
        dist = importlib.metadata.distribution(name)
    except importlib.metadata.PackageNotFoundError:
        print("not installed:", name)
        continue
    meta = dist.metadata
    if name in {r[0].removeprefix("python-") for r in rows}:
        continue
    rows.append((f"python: {meta['Name']}", dist.version, meta.get("License-Expression") or
                 (meta.get("License") or "see file").splitlines()[0], "", f"https://pypi.org/project/{name}/{dist.version}/"))
    if not copy_dist(dist, name) and not standard_text(name, rows[-1][2]):
        bare.append(f"{name} ({rows[-1][2]})")

version = (ffmpeg / "version").read_text().strip()
rows.append(("ffmpeg (AAC and Apple Lossless decoders only)", version, "LGPL-2.1-or-later", "https://ffmpeg.org",
             f"https://ffmpeg.org/releases/ffmpeg-{version}.tar.xz, built by packaging/windows/ffmpeg.sh"))
(out / "ffmpeg").mkdir(exist_ok=True)
shutil.copy(ffmpeg / "COPYING.LGPLv2.1", out / "ffmpeg")

root = Path(__file__).resolve().parents[2]
shutil.copy(root / "LICENSE", bundle / "LICENSE.txt")
lines = ["Lectern is free software under the GNU GPL, version 3 or later (LICENSE.txt).",
         "Source code: https://github.com/dork40/lectern", "",
         "This folder also contains the programs and libraries below, unchanged, as built by the MSYS2",
         "project or published on PyPI. Their licence texts are in this folder. The page given for each",
         "one links to its source code and to the recipe it was built with.", ""]
for name, version, licence, url, source in rows:
    lines += [f"{name} {version}", f"    licence: {licence or 'see file'}", *([f"    {url}"] if url else []),
              f"    source:  {source}"]
(out / "README.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
print(f"{len(rows)} components")
if bare:
    sys.exit("no licence text for: " + ", ".join(bare))
if unknown:
    sys.exit("files of unknown origin: " + ", ".join(unknown))
