# PyInstaller recipe for the Windows program; run by build.sh inside MSYS2 (UCRT64).
import re
from pathlib import Path

from PyInstaller.utils.hooks import collect_submodules
from PyInstaller.utils.win32.versioninfo import (FixedFileInfo, StringFileInfo, StringStruct, StringTable,
                                                 VarFileInfo, VarStruct, VSVersionInfo)

root = Path(SPECPATH).parents[1]
version = re.search(r'^VERSION = "([^"]+)"', (root / "lectern/const.py").read_text(), re.M).group(1)
numbers = tuple(int(n) for n in (version.split(".") + ["0"] * 4)[:4])

# Only what the player uses: files it can open, its effects, the encoder for DLNA/Roku, sound output.
GST = ["coreelements", "playback", "typefindfunctions", "app", "autodetect", "wasapi", "wasapi2", "directsound",
       "audioconvert", "audioresample", "volume", "audiofx", "equalizer", "level", "replaygain", "soundtouch",
       "isomp4", "id3demux", "apetag", "audioparsers", "mpg123", "ogg", "opus", "opusparse", "vorbis", "flac",
       "libav", "lame"]

a = Analysis(
    [str(root / "packaging/windows/lectern_app.py")],
    pathex=[str(root)],
    datas=[(str(root / "lectern/icons"), "lectern/icons"), (str(root / "lectern/ui/style.css"), "lectern/ui"),
           (str(root / "data/icons/hicolor"), "share/icons/hicolor")],
    hiddenimports=collect_submodules("lectern.win") + collect_submodules("pychromecast")
    + collect_submodules("zeroconf") + ["cairo", "gi._gi_cairo"],
    hooksconfig={"gi": {"icons": ["Adwaita"], "themes": [], "languages": [],
                        "module-versions": {"Gtk": "4.0", "Gdk": "4.0"}},
                 "gstreamer": {"include_plugins": GST}},
    excludes=["tkinter", "test", "unittest", "pydoc_data", "numpy", "PIL", "lectern.airplay", "cryptography"],
)

drop = re.compile(r"share[\\/](locale|themes|fonts)[\\/]|share[\\/]icons[\\/]Adwaita[\\/](cursors|\d+x\d+|scalable)[\\/]", re.I)
a.datas = [d for d in a.datas if not drop.search(d[0])]

strings = StringTable("040904B0", [
    StringStruct("CompanyName", "Lectern contributors"), StringStruct("FileDescription", "Lectern"),
    StringStruct("FileVersion", version), StringStruct("ProductName", "Lectern"),
    StringStruct("ProductVersion", version), StringStruct("LegalCopyright", "GPL-3.0-or-later"),
    StringStruct("OriginalFilename", "Lectern.exe")])
info = VSVersionInfo(ffi=FixedFileInfo(filevers=numbers, prodvers=numbers),
                     kids=[StringFileInfo([strings]), VarFileInfo([VarStruct("Translation", [1033, 1200])])])

exe = EXE(PYZ(a.pure), a.scripts, [], exclude_binaries=True, name="Lectern", console=False, version=info,
          icon=str(root / "build/windows/lectern.ico"), upx=False)
COLLECT(exe, a.binaries, a.datas, name="Lectern", upx=False)
