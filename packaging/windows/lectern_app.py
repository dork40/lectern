"""Entry point of the Windows program (see lectern.spec)."""
import os
import sys

if os.environ.pop("MSYSTEM", None):
    # Started from Git Bash or MSYS2: this Python would then write paths with "/" instead of "\\"
    # and not recognise its own library. Start again without that variable.
    import subprocess
    env = dict(os.environ, PYINSTALLER_RESET_ENVIRONMENT="1")
    sys.exit(subprocess.Popen([sys.executable, *sys.argv[1:]], env=env).wait())

from lectern.app import main  # noqa: E402

sys.exit(main())
