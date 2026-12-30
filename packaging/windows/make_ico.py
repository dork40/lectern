"""PNG files -> one .ico (sizes up to 256 px, stored as PNG). Usage: make_ico.py out.ico 16.png 32.png ..."""
import struct
import sys

out, *pngs = sys.argv[1:]
images = [open(p, "rb").read() for p in pngs]
offset, head, body = 6 + 16 * len(images), struct.pack("<HHH", 0, 1, len(images)), b""
for data in images:
    w, h = struct.unpack(">II", data[16:24])
    head += struct.pack("<BBBBHHII", w % 256, h % 256, 0, 0, 1, 32, len(data), offset + len(body))
    body += data
with open(out, "wb") as f:
    f.write(head + body)
