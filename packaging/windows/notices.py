"""Write the licences of everything in the bundle next to it. Run inside MSYS2 after PyInstaller.

Every file that came from an MSYS2 package is traced back to that package; its licence texts are
copied and its exact version and source address are listed.
Usage: notices.py dist/Lectern
"""
import hashlib
import importlib.metadata
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

bundle = Path(sys.argv[1])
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


packages, unknown = {}, []
for f in sorted(p for p in bundle.rglob("*") if p.is_file() and out not in p.parents):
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
    if not copied:
        print("no licence file in package:", pkg)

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
    for f in dist.files or []:
        if re.search(r"licen[cs]e|copying|notice", f.name, re.I) and Path(dist.locate_file(f)).is_file():
            (out / name).mkdir(exist_ok=True)
            shutil.copy(dist.locate_file(f), out / name / f.name)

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
if unknown:
    sys.exit("files of unknown origin: " + ", ".join(unknown))
