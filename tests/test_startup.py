import subprocess
import sys


def test_app_import_does_not_load_pychromecast():
    """pychromecast is slow to import; it must load only when casting is used."""
    code = "import sys, lectern.app; print('pychromecast' in sys.modules)"
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True)
    assert out.stdout.strip().endswith("False")
