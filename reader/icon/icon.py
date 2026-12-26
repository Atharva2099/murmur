"""Makes Murmur Reader's icon out of the painted starling (night.png, night-small.png; see starling.py).

    uv run --with pillow icon/icon.py [preview.png]

Writes AppIcon.icns beside this file: iconutil's, with its pictures packed tighter and none twice.
"""
import io
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

here = Path(__file__).resolve().parent
SIDE = 1024
SS = 4


def master(name):
    """The painting in the rounded square macOS icons have, on a 1024 grid, with its shadow."""
    shape = Image.new("L", (SIDE * SS, SIDE * SS))
    ImageDraw.Draw(shape).rounded_rectangle([100 * SS, 100 * SS, 924 * SS, 924 * SS], 185 * SS, fill=255)
    shape = shape.resize((SIDE, SIDE), Image.LANCZOS)
    shadow = Image.new("RGBA", (SIDE, SIDE))
    shadow.paste((0, 0, 0, 90), (0, 12), shape)
    icon = Image.new("RGBA", (SIDE, SIDE))
    icon.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(16)))
    art = Image.open(here / name).convert("RGBA").resize((SIDE, SIDE), Image.LANCZOS)
    art.putalpha(shape)
    icon.alpha_composite(art)
    return icon


large, small = master("night.png"), master("night-small.png")


def at(pixels):
    return (small if pixels <= 32 else large).resize((pixels, pixels), Image.LANCZOS)


def packed(icns):
    """The same pixels in fewer bytes. iconutil stores the 256 and 512 pictures twice, as the double
    size of the one below too; macOS finds them by their pixels, so once will do."""
    out, at = [], 8
    while at < len(icns):
        kind, size = struct.unpack(">4sI", icns[at : at + 8])
        data = icns[at + 8 : at + size]
        at += size
        if kind in (b"ic13", b"ic14", b"info"):
            continue
        if data.startswith(b"\x89PNG"):
            picture = io.BytesIO()
            Image.open(io.BytesIO(data)).save(picture, "PNG", optimize=True)
            data = min(data, picture.getvalue(), key=len)
        out.append(struct.pack(">4sI", kind, len(data) + 8) + data)
    body = b"".join(out)
    return struct.pack(">4sI", b"icns", len(body) + 8) + body


with tempfile.TemporaryDirectory() as tmp:
    iconset = Path(tmp) / "AppIcon.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        at(size).save(iconset / f"icon_{size}x{size}.png")
        at(size * 2).save(iconset / f"icon_{size}x{size}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", "-o", Path(tmp) / "all.icns", iconset], check=True)
    (here / "AppIcon.icns").write_bytes(packed((Path(tmp) / "all.icns").read_bytes()))
if len(sys.argv) > 1:
    at(1024).save(sys.argv[1])
