"""Draws Murmur Reader's icon: a page on warm ink, one line of it being read, and the section ticks.

    uv run --with pillow icon/icon.py [preview.png]

Writes AppIcon.icns beside this file (with iconutil). Drawn at four times the size and scaled down.
"""
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

# bar::style::HIGHLIGHT.
YELLOW = (255, 232, 107)
PAGE = (246, 242, 234)
LINE = (178, 170, 158)
TICK = (246, 242, 234)
GROUND_TOP, GROUND_FOOT = (78, 70, 64), (37, 34, 33)
SS = 4


def box(x0, y0, x1, y1):
    return [x0 * SS, y0 * SS, x1 * SS, y1 * SS]


def master(pixels):
    """The icon on a 1024 grid; small sizes get fewer, thicker marks."""
    side = 1024 * SS
    icon = Image.new("RGBA", (side, side))
    shape = Image.new("L", (side, side))
    ImageDraw.Draw(shape).rounded_rectangle(box(100, 100, 924, 924), 185 * SS, fill=255)

    shadow = Image.new("RGBA", (side, side))
    shadow.paste((0, 0, 0, 90), (0, 12 * SS), shape)
    icon.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(16 * SS)))

    column = Image.new("RGB", (1, 2))
    column.putpixel((0, 0), GROUND_TOP)
    column.putpixel((0, 1), GROUND_FOOT)
    icon.paste(column.resize((side, side), Image.BILINEAR), (0, 0), shape)

    d = ImageDraw.Draw(icon)

    def bar(x0, y, x1, height, fill):
        d.rounded_rectangle(box(x0, y - height / 2, x1, y + height / 2), height / 2 * SS, fill=fill)

    if pixels <= 32:
        # Three lines and three ticks, each at least a pixel or two thick.
        d.rounded_rectangle(box(190, 190, 690, 834), 56 * SS, fill=PAGE)
        bar(262, 340, 618, 76, LINE)
        d.rounded_rectangle(box(232, 447, 648, 577), 34 * SS, fill=YELLOW)
        bar(262, 512, 600, 76, (92, 78, 30))
        bar(262, 684, 540, 76, LINE)
        for i, y in enumerate((392, 512, 632)):
            bar(744 if i == 1 else 776, y, 872, 60, YELLOW if i == 1 else TICK)
    else:
        under = Image.new("RGBA", (side, side))
        ImageDraw.Draw(under).rounded_rectangle(box(222, 224, 690, 826), 36 * SS, fill=(0, 0, 0, 110))
        icon.alpha_composite(under.filter(ImageFilter.GaussianBlur(18 * SS)))
        d.rounded_rectangle(box(222, 208, 690, 816), 36 * SS, fill=PAGE)
        for y, end in ((300, 620), (368, 596), (580, 626), (648, 588), (716, 500)):
            bar(286, y, end, 30, LINE)
        d.rounded_rectangle(box(264, 434, 648, 514), 18 * SS, fill=YELLOW)
        bar(286, 474, 620, 30, (92, 78, 30))
        for i, y in enumerate((438, 512, 586)):
            bar(766 if i == 1 else 796, y, 856, 24, YELLOW if i == 1 else TICK)
    return icon


def at(pixels):
    return master(pixels).resize((pixels, pixels), Image.LANCZOS)


here = Path(__file__).resolve().parent
with tempfile.TemporaryDirectory() as tmp:
    iconset = Path(tmp) / "AppIcon.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        at(size).save(iconset / f"icon_{size}x{size}.png")
        at(size * 2).save(iconset / f"icon_{size}x{size}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", "-o", here / "AppIcon.icns", iconset], check=True)
if len(sys.argv) > 1:
    preview = Path(sys.argv[1])
    at(1024).save(preview)
    # The small ones too, as they are and blown up to be looked at.
    for size in (128, 32, 16):
        at(size).resize((size * (1 if size == 128 else 8),) * 2, Image.NEAREST).save(preview.with_name(f"{preview.stem}-{size}.png"))
