"""Makes Murmur Reader's icon out of the painted starling (night.png, night-small.png; see starling.py).

    uv run --with pillow icon/icon.py [preview.png]

Writes AppIcon.icns beside this file (with iconutil).
"""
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


with tempfile.TemporaryDirectory() as tmp:
    iconset = Path(tmp) / "AppIcon.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        at(size).save(iconset / f"icon_{size}x{size}.png")
        at(size * 2).save(iconset / f"icon_{size}x{size}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", "-o", here / "AppIcon.icns", iconset], check=True)
if len(sys.argv) > 1:
    at(1024).save(sys.argv[1])
