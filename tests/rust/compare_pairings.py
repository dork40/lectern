#!/usr/bin/env python3
"""AirPlay pairings from the Rust version and from the Python version: each pairs with the same stand-in, each reads what
the other one stored, and both give OwnTone the same settings and keys.

    tests/rust/compare_pairings.py [--pyatv]

--pyatv takes the simulated TV of the pyatv project instead of the one in fake_devices.py. Everything happens in a private
network.
"""
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent.parent
TOOL = os.environ.get("LECTERN_TOOL", str(HERE / "target/debug/lectern-tool"))
TV, CODE = "10.77.0.5", "1234"
SETUP = ("ip link set lo up; ip link add dummy0 type dummy; for i in 1 2 3 4 5; do ip addr add 10.77.0.$i/24 dev dummy0; "
         "done; ip link set dummy0 up; ip route add default dev dummy0; exec \"$@\"")


def pyatv_tv():
    import asyncio
    from pyatv.protocols.airplay.server_auth import AirPlayServerAuth
    from pyatv.support.http import BasicHttpServer, http_server

    class FakeTV(AirPlayServerAuth):
        def enable_encryption(self, output_key, input_key):
            pass

    async def serve():
        router = FakeTV("Fake TV", pin=int(CODE))
        await http_server(lambda: BasicHttpServer(router), TV, 7000)
        await asyncio.Event().wait()
    threading.Thread(target=lambda: asyncio.run(serve()), daemon=True).start()
    time.sleep(1)


def main():
    if "--private" not in sys.argv:
        os.execvp("unshare", ["unshare", "--map-root-user", "--net", "sh", "-c", SETUP, "sh", sys.executable, __file__, "--private",
                              *sys.argv[1:]])
    tmp = tempfile.TemporaryDirectory(prefix="lectern-pairings-")
    data = Path(tmp.name) / "data/lectern"
    data.mkdir(parents=True)
    os.environ.update(XDG_DATA_HOME=str(data.parent), LECTERN_OWNTONE=str(HERE / "tests/rust/fake_owntone.py"),
                      FAKE_CODE=CODE, USER="tester")
    sys.path.insert(0, str(HERE))
    from lectern import airplay
    fakes = None
    if "--pyatv" in sys.argv:
        pyatv_tv()
    else:
        fakes = subprocess.Popen(["/usr/bin/python3", HERE / "tests/rust/fake_devices.py"], stdout=subprocess.PIPE)
        fakes.stdout.readline()
    file = airplay.PAIRINGS_FILE
    assert file == data / "airplay-pairings.json"

    def rust(*args):
        r = subprocess.run([TOOL, *map(str, args)], capture_output=True, text=True)
        return r.returncode, r.stdout + r.stderr
    try:
        code, out = rust("pair", TV, "4321", "A1:00:00:00:00:01", "Küche ☃")
        assert code and "wrong code" in out and not file.exists(), out
        code, out = rust("pair", TV, CODE, "A1:00:00:00:00:01", "Küche ☃")
        assert code == 0, out
        first = airplay.load_pairings()
        assert first["A1:00:00:00:00:01"]["name"] == "Küche ☃" and len(first["A1:00:00:00:00:01"]["auth_key"]) == 192
        pairing = airplay.Pairing(TV, airplay.owntone_pairing_id())
        pairing.begin()
        seed, _, key = pairing.finish(CODE)
        airplay.save_pairing("A1:00:00:00:00:02", "Den \"TV\"", airplay.owntone_auth_key(seed, key))
        both = json.loads(file.read_text())
        both["A1:00:00:00:00:02"]["of a later version"] = [1, 2.50]
        file.write_text(json.dumps(both, indent=1))
        before = file.read_bytes()
        code, out = rust("pair", TV, CODE, "A1:00:00:00:00:03", "Bath")
        assert code == 0, out
        after = airplay.load_pairings()
        assert {k: after[k] for k in both} == both and list(after) == [*both, "A1:00:00:00:00:03"]
        assert file.read_bytes().startswith(before[:-2]), "written in the same form"
        assert file.stat().st_mode & 0o777 == 0o600

        seen = {}
        for who in ("python", "rust", "python again"):
            if who == "rust":
                code, out = rust("owntone")
                assert code == 0, out
            else:
                o = airplay.OwnTone()
                o.start()
                o.stop()
            with sqlite3.connect(data / "owntone/owntone.db") as db:
                rows = db.execute("SELECT * FROM speakers ORDER BY id").fetchall()
                schema = db.execute("SELECT sql FROM sqlite_master").fetchall()
            seen[who] = (data / "owntone/owntone.conf").read_text(), rows, schema
            assert (data / "owntone/music/lectern.pcm").is_fifo() and (data / "owntone/music/lectern.pcm.metadata").is_fifo()
        assert len(seen["python"][1]) == 3
        # a quote in a name would break OwnTone's settings; Python writes it as it is
        assert seen["rust"][0] == seen["python"][0].replace('"Den "TV""', '"Den TV"'), seen
        assert seen["rust"][1:] == seen["python"][1:] == seen["python again"][1:]
    finally:
        if fakes:
            fakes.kill()
    print("pairings and OwnTone's settings: the same from both versions")


if __name__ == "__main__":
    main()
