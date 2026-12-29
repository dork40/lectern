#!/usr/bin/env python3
"""Stand-ins for a Chromecast, a Roku, a DLNA player and an AirPlay TV, for run_window_tests.sh.

They only work in a private network (`unshare -n`) with the addresses 10.77.0.1 to .5, so no real device can ever be
found or be told anything. They announce themselves the way real ones do (mDNS, SSDP), fetch what they are given, and
keep a clock instead of making sound. http://10.77.0.1:9999/log tells what happened since the last time and
/set?device=roku&limited=1 changes something, as somebody with the remote control would.
"""
import html
import json
import os
import re
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST, CAST, ROKU, DLNA, TV = (f"10.77.0.{i}" for i in range(1, 6))
TV_ID, CODE = "AA:BB:CC:00:11:22", os.environ.get("FAKE_CODE", "0123")
LOG, LOCK = [], threading.Lock()


def note(device, what, **more):
    with LOCK:
        LOG.append({"device": device, "what": what, **more})


def fetch(device, url, headers=None, all_of_it=False):
    """What a device does with an address: ask for it and look at the beginning."""
    request = urllib.request.Request(url, headers=headers or {})
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=20) as r:
        first = r.read(4096)
        audio = first[:3] == b"ID3" or first[:1] == b"\xff" or first[4:8] == b"ftyp" or first[:4] in (b"fLaC", b"OggS")
        note(device, "fetched", path=urllib.parse.urlparse(url).path.split("/")[1], status=r.status, audio=audio,
             type=r.headers["Content-Type"], range=r.headers["Content-Range"])
        if all_of_it:
            n = len(first)
            while part := r.read(1 << 16):
                n += len(part)
            note(device, "stream ended", bytes=n)


def in_background(f, *args, **more):
    def run():
        try:
            f(*args, **more)
        except OSError as e:
            note("?", "failed", error=str(e))
    threading.Thread(target=run, daemon=True).start()


class Clock:
    """The place in what is played."""

    def __init__(self):
        self.state, self.base, self.since = "idle", 0.0, 0.0

    def position(self):
        return self.base + (time.monotonic() - self.since if self.state == "playing" else 0.0)

    def go(self, state, position=None):
        self.base = self.position() if position is None else position
        self.state, self.since = state, time.monotonic()


class Http(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, code, body=b"", kind="text/xml"):
        body = body if isinstance(body, bytes) else body.encode()
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        return self.rfile.read(int(self.headers["Content-Length"] or 0))


def serve(host, port, handler):
    server = ThreadingHTTPServer((host, port), handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()


# ---------------------------------------------------------------- Chromecast
def varint(n):
    out = b""
    while n > 127:
        out, n = out + bytes([n & 127 | 128]), n >> 7
    return out + bytes([n])


def pack(source, to, namespace, data):
    texts = ((2, source), (3, to), (4, namespace), (6, json.dumps(data)))
    parts = {n: varint(n << 3 | 2) + varint(len(t.encode())) + t.encode() for n, t in texts}
    message = b"\x08\x00" + parts[2] + parts[3] + parts[4] + b"\x28\x00" + parts[6]
    return struct.pack(">I", len(message)) + message


def unpack(d):
    out, i = {}, 0

    def number():
        nonlocal i
        n = shift = 0
        while True:
            b, i = d[i], i + 1
            n, shift = n | (b & 127) << shift, shift + 7
            if b < 128:
                return n
    while i < len(d):
        key = number()
        if key & 7 == 0:
            out[key >> 3] = number()
        else:
            n = number()
            out[key >> 3], i = d[i:i + n].decode(), i + n
    return out[2], out[3], out[4], json.loads(out[6])


class Chromecast:
    clock, volume, app, session, reason, media = Clock(), 0.8, None, 0, None, None

    def __init__(self):
        folder = tempfile.mkdtemp()
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes",
                        "-keyout", f"{folder}/key", "-out", f"{folder}/cert", "-days", "2", "-subj", "/CN=stand-in"],
                       check=True, stderr=subprocess.DEVNULL)
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(f"{folder}/cert", f"{folder}/key")
        self.socket = socket.create_server((CAST, 8009))
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            c, _ = self.socket.accept()
            self.line = c.dup()
            in_background(self.talk, c)

    def talk(self, c):
        with self.context.wrap_socket(c, server_side=True) as s:
            lock, done = threading.Lock(), threading.Event()

            def send(source, to, namespace, data):
                with lock:
                    s.sendall(pack(source, to, namespace, data))

            def pings():
                while not done.wait(2):
                    send("receiver-0", "sender-0", "urn:x-cast:com.google.cast.tp.heartbeat", {"type": "PING"})
            in_background(pings)
            stream = s.makefile("rb")
            try:
                while head := stream.read(4):
                    source, to, namespace, data = unpack(stream.read(struct.unpack(">I", head)[0]))
                    answer = self.answer(namespace.rsplit(".", 1)[1], data)
                    if answer:
                        send(to, source, namespace, {**answer, "requestId": data.get("requestId", 0)})
            finally:
                done.set()
                note("chromecast", "hung up")

    def receiver(self):
        apps = [{"appId": self.app, "displayName": "Player", "sessionId": f"s{self.session}", "statusText": "",
                 "transportId": f"t{self.session}", "namespaces": []}] if self.app else []
        return {"type": "RECEIVER_STATUS", "status": {"applications": apps, "volume": {"level": self.volume, "muted": False}}}

    def status(self):
        if self.media is None:
            return {"type": "MEDIA_STATUS", "status": []}
        entry = {"mediaSessionId": self.media, "playbackRate": 1, "playerState": self.clock.state.upper(),
                 "currentTime": self.clock.position(), "supportedMediaCommands": 15}
        if self.reason:
            entry["idleReason"] = self.reason
        return {"type": "MEDIA_STATUS", "status": [entry]}

    def answer(self, channel, d):
        kind = d["type"]
        if channel == "heartbeat":
            if kind == "PING":
                return {"type": "PONG"}
            return note("chromecast", "PONG")
        if channel == "connection":
            return None
        if kind != "GET_STATUS":
            note("chromecast", kind, **{k: v for k, v in d.items() if k in ("volume", "currentTime", "resumeState", "autoplay")},
                 metadata=d.get("media", {}).get("metadata"))
        if channel == "receiver":
            if kind == "LAUNCH":
                self.app, self.session, self.media = d["appId"], self.session + 1, None
            elif kind == "STOP":
                self.app, self.media = None, None
                self.clock.go("idle")
            elif kind == "SET_VOLUME":
                self.volume = d["volume"]["level"]
            return self.receiver()
        if kind == "LOAD":
            self.media, self.reason = (self.media or 0) + 1, None
            self.clock.go("playing" if d["autoplay"] else "paused", d.get("currentTime") or 0)
            try:
                fetch("chromecast", d["media"]["contentId"], {"Range": "bytes=0-65535"})
            except OSError:         # something else was loaded meanwhile
                self.clock.go("idle", 0)
                return {"type": "LOAD_FAILED"}
        elif kind != "GET_STATUS" and self.media is None:
            return {"type": "INVALID_REQUEST"}
        elif kind == "PLAY":
            self.clock.go("playing")
        elif kind == "PAUSE":
            self.clock.go("paused")
        elif kind == "SEEK":
            self.clock.go("playing" if d["resumeState"] == "PLAYBACK_START" else "paused", d["currentTime"])
        return self.status()

    def set(self, q):
        if "finished" in q:
            self.reason = "FINISHED"
            self.clock.go("idle", 0)
        if "error" in q:
            self.reason = "ERROR"
            self.clock.go("idle", 0)
        if "closed" in q:
            self.app = self.media = None
            self.clock.go("idle", 0)
        if "state" in q:
            self.clock.go(q["state"])
        if "cut" in q:
            self.line.shutdown(socket.SHUT_RDWR)


# --------------------------------------------------------------------- Roku
class Roku(Http):
    clock, limited, assistant, app = Clock(), False, True, None

    def do_GET(self):
        r, path = Roku, urllib.parse.urlparse(self.path).path
        if path == "/query/device-info":
            mode = "limited" if r.limited else "enabled"
            return self.reply(200, "<device-info><user-device-name>Den &amp; Roku</user-device-name>"
                                   f"<ecp-setting-mode>{mode}</ecp-setting-mode></device-info>")
        if path == "/query/active-app":
            on = r.app if r.clock.state != "idle" else None
            return self.reply(200, f'<active-app><app id="{on}">Player</app></active-app>' if on else "<active-app/>")
        if path == "/query/media-player":
            if r.limited:
                return self.reply(403, "ECP command not allowed in Limited mode.")
            state = {"playing": "play", "paused": "pause", "idle": "close"}[r.clock.state]
            place = f"<position>{int(r.clock.position() * 1000)} ms</position>"
            return self.reply(200, f'<player error="false" state="{state}">{place}</player>')
        self.reply(404)

    def do_POST(self):
        self.body()
        r, u = Roku, urllib.parse.urlparse(self.path)
        q = dict(urllib.parse.parse_qsl(u.query))
        note("roku", u.path, **{k: v for k, v in q.items() if k != "u"})
        if u.path.startswith(("/launch/", "/input/")):
            app = u.path.split("/")[2]
            if app == "782875" and not r.assistant or app != "782875":
                return self.reply(404)
            r.app = app
            in_background(self.start, q["u"])
        elif u.path == "/keypress/Play":
            r.clock.go({"playing": "paused"}.get(r.clock.state, "playing"))
        elif u.path == "/keypress/Back":
            r.clock.go("idle")
        self.reply(200)

    @staticmethod
    def start(url):
        time.sleep(0.4)
        Roku.clock.go("playing", 0)
        fetch("roku", url, all_of_it=True)

    @staticmethod
    def set(q):
        Roku.limited = q.get("limited", str(int(Roku.limited))) == "1"
        Roku.assistant = q.get("assistant", str(int(Roku.assistant))) == "1"
        if "state" in q:
            Roku.clock.go(q["state"])


# --------------------------------------------------------------------- DLNA
class Dlna(Http):
    clock, volume, deaf = Clock(), 40, False

    def do_GET(self):
        service = "<service><serviceType>urn:schemas-upnp-org:service:{0}:1</serviceType><controlURL>/{0}</controlURL></service>"
        self.reply(200, '<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device>'
                        "<friendlyName>Kitchen &lt;Speaker&gt;</friendlyName><modelName>Stand-in</modelName><serviceList>"
                        + service.format("RenderingControl") + service.format("AVTransport") + "</serviceList></device></root>")

    def do_POST(self):
        d, text = Dlna, self.body().decode()
        action = self.headers["SOAPACTION"].strip('"').split("#")[1]
        value = lambda name: html.unescape(re.search(f"<{name}>(.*?)</{name}>", text, re.S)[1])  # noqa: E731
        out = ""
        if not action.startswith("Get"):
            more = {"about": value("CurrentURIMetaData")} if action == "SetAVTransportURI" else {}
            if action == "SetVolume":
                d.volume = more["volume"] = int(value("DesiredVolume"))
            note("dlna", action, **more)
        if action == "SetAVTransportURI":
            d.clock.go("idle", 0)
            if not d.deaf:
                fetch("dlna", value("CurrentURI"))
        elif action in ("Play", "Pause", "Stop"):
            d.clock.go({"Play": "playing", "Pause": "paused", "Stop": "idle"}[action])
        elif action == "GetTransportInfo":
            state = {"playing": "PLAYING", "paused": "PAUSED_PLAYBACK", "idle": "STOPPED"}[d.clock.state]
            out = f"<CurrentTransportState>{state}</CurrentTransportState>"
        elif action == "GetPositionInfo":
            s = int(d.clock.position())
            out = f"<RelTime>{s // 3600}:{s // 60 % 60:02}:{s % 60:02}</RelTime>"
        elif action == "GetVolume":
            out = f"<CurrentVolume>{d.volume}</CurrentVolume>"
        self.reply(200, '<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>'
                        f'<u:{action}Response xmlns:u="x">{out}</u:{action}Response></s:Body></s:Envelope>')

    @staticmethod
    def set(q):
        Dlna.deaf = q.get("deaf") == "1"
        if "state" in q:
            Dlna.clock.go(q["state"], 0 if q["state"] == "idle" else None)


# ---------------------------------------------------- AirPlay: only the pairing
class AirPlay(Http):
    """The TV's side of HomeKit's pair-setup, written after the specification."""

    N = int("FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DD"
            "EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED"
            "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F"
            "83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3B"
            "E39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA0510"
            "15728E5A8AAAC42DAD33170D04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7DB3970F85A6E1E4C7"
            "ABF5AE8CDB0933D71E8C94E04A25619DCEE3D2261AD2EE6BF12FFA06D98A0864D87602733EC86A64521F2B18177B200C"
            "BBE117577A615D6C770988C0BAD946E208E24FA074E5AB3143DB5BFCE0FD108E4B82D120A93AD2CAFFFFFFFFFFFFFFFF", 16)

    @staticmethod
    def read(d):
        out, last = {}, None
        while d:
            kind, n = d[0], d[1]
            out[kind] = out[kind] + d[2:2 + n] if kind == last else d[2:2 + n]
            last, d = kind, d[2 + n:]
        return out

    @staticmethod
    def write(*items):
        out = b""
        for kind, value in items:
            for i in range(0, max(len(value), 1), 255):
                part = value[i:i + 255]
                out += bytes([kind, len(part)]) + part
        return out

    def do_POST(self):
        from hashlib import sha512
        from cryptography.exceptions import InvalidSignature, InvalidTag
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
        from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
        from cryptography.hazmat.primitives.hashes import SHA512
        from cryptography.hazmat.primitives.kdf.hkdf import HKDF
        from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

        def h(*parts):
            return sha512(b"".join(parts)).digest()

        def derive(what):
            return HKDF(SHA512(), 32, f"Pair-Setup-{what}-Salt".encode(), f"Pair-Setup-{what}-Info".encode()).derive(self.key)
        number, plain = int.from_bytes, lambda n: n.to_bytes((n.bit_length() + 7) // 8, "big")
        wide, big = lambda n: n.to_bytes(384, "big"), self.N
        body = self.body()
        if self.path == "/pair-pin-start":
            note("airplay", "shows a code")
            return self.reply(200)
        d = self.read(body)
        step = d[6][0]
        if step == 1:
            self.salt, self.b = os.urandom(16), number(os.urandom(32), "big")
            x = number(h(self.salt, h(b"Pair-Setup:" + CODE.encode())), "big")
            self.v = pow(5, x, big)
            self.B = (number(h(plain(big), wide(5)), "big") * self.v + pow(5, self.b, big)) % big
            return self.reply(200, self.write((6, b"\x02"), (2, self.salt), (3, plain(self.B))))
        if step == 3:
            a = number(d[3], "big")
            u = number(h(wide(a), wide(self.B)), "big")
            self.key = h(plain(pow(a * pow(self.v, u, big), self.b, big)))
            mixed = bytes(p ^ q for p, q in zip(h(plain(big)), h(b"\x05")))
            proof = h(mixed, h(b"Pair-Setup"), self.salt, plain(a), plain(self.B), self.key)
            if proof != d[4]:
                note("airplay", "wrong code")
                return self.reply(200, self.write((6, b"\x04"), (7, b"\x02")))
            return self.reply(200, self.write((6, b"\x04"), (4, h(plain(a), proof, self.key))))
        box = ChaCha20Poly1305(derive("Encrypt"))
        try:
            inner = self.read(box.decrypt(b"\0\0\0\0PS-Msg05", d[5], b""))
            Ed25519PublicKey.from_public_bytes(inner[3]).verify(inner[10], derive("Controller-Sign") + inner[1] + inner[3])
        except (InvalidTag, InvalidSignature):
            note("airplay", "bad keys")
            return self.reply(200, self.write((6, b"\x06"), (7, b"\x02")))
        own = Ed25519PrivateKey.generate()
        public = own.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
        sign = own.sign(derive("Accessory-Sign") + TV_ID.encode() + public)
        note("airplay", "paired", id=inner[1].decode(), controller=inner[3].hex(), key=public.hex())
        inner = self.write((1, TV_ID.encode()), (3, public), (10, sign))
        self.reply(200, self.write((6, b"\x06"), (5, box.encrypt(b"\0\0\0\0PS-Msg06", inner, b""))))


# ------------------------------------------------------------ being found
def name(text):
    return b"".join(bytes([len(p.encode())]) + p.encode() for p in text.split(".") if p) + b"\0"


def announcement(service, label, host, port, texts):
    """An mDNS answer with everything about one device."""
    full, target = bytes([len(label.encode())]) + label.encode() + name(service), name(f"h{host.replace('.', '-')}.local")
    text = b"".join(bytes([len(t.encode())]) + t.encode() for t in texts)
    records = ((name(service), 12, 1, full), (full, 33, 0x8001, struct.pack(">HHH", 0, 0, port) + target),
               (full, 16, 0x8001, text), (target, 1, 0x8001, socket.inet_aton(host)))
    out = struct.pack(">HHHHHH", 0, 0x8400, 0, len(records), 0, 0)
    for owner, kind, cls, data in records:
        out += owner + struct.pack(">HHIH", kind, cls, 120, len(data)) + data
    return out


def multicast(group, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    s.bind((group, port))
    s.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, socket.inet_aton(group) + socket.inet_aton(HOST))
    return s


def mdns():
    services = {
        "_googlecast._tcp.local": announcement("_googlecast._tcp.local", "stand-in-1", CAST, 8009,
                                               ["id=1", "fn=Living Room", "md=Chromecast Ultra", "ca=4101"]),
        "_airplay._tcp.local": announcement("_airplay._tcp.local", "Bedroom TV", TV, 7000,
                                            [f"deviceid={TV_ID}", "model=Stand-in", "integrator=Nobody"]),
    }
    s = multicast("224.0.0.251", 5353)
    out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    out.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    out.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    out.bind((HOST, 5353))
    out.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(HOST))
    while True:
        d, _ = s.recvfrom(9000)
        if d[2] & 0x80:
            continue  # an answer
        for service, answer in services.items():
            if name(service) in d:
                out.sendto(answer, ("224.0.0.251", 5353))


def ssdp():
    s = multicast("239.255.255.250", 1900)
    while True:
        d, sender = s.recvfrom(9000)
        for target, host, place in ((b"roku:ecp", ROKU, f"http://{ROKU}:8060/"),
                                    (b"MediaRenderer:1", DLNA, f"http://{DLNA}:8200/about.xml")):
            if target in d:
                out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                out.bind((host, 0))
                out.sendto(f"HTTP/1.1 200 OK\r\nLocation: {place}\r\nST: x\r\n\r\n".encode(), sender)
                out.close()


class Control(Http):
    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        q = dict(urllib.parse.parse_qsl(u.query))
        if u.path == "/set":
            {"chromecast": CHROMECAST, "roku": Roku, "dlna": Dlna}[q.pop("device")].set(q)
        with LOCK:
            out = json.dumps(LOG)
            if u.path == "/log":
                LOG.clear()
        self.reply(200, out, "application/json")


if __name__ == "__main__":
    if any(i[1] not in ("lo", "dummy0", "dummy1") for i in socket.if_nameindex()):
        sys.exit("only in a private network; see run_window_tests.sh")
    CHROMECAST = Chromecast()
    for place in ((ROKU, 8060, Roku), (DLNA, 8200, Dlna), (TV, 7000, AirPlay)):
        serve(*place)
    for f in (mdns, ssdp):
        threading.Thread(target=f, daemon=True).start()
    serve(HOST, 9999, Control)
    print("ready", flush=True)
    threading.Event().wait()
