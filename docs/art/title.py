"""Letters the name into the banner's empty sky.
    uv run --with numpy --with pillow python title.py painting.png banner.jpg
"""
import sys
from PIL import Image, ImageDraw, ImageFont, ImageFilter, ImageChops
import numpy as np
im = Image.open(sys.argv[1]).convert("RGB"); W, H = im.size
f = ImageFont.truetype("/System/Library/Fonts/Supplemental/Charter.ttc", 250, index=0)
m = Image.new("L", im.size); d = ImageDraw.Draw(m); d.text((150, 96), "Murmur", font=f, fill=255)
# painted, not printed: the strokes below show in the letters' tone, and the edge is uneven
g = np.random.default_rng(3); n = Image.fromarray((g.random((H // 6, W // 6)) * 255).astype("u1")).resize((W, H), Image.BICUBIC)
a = np.asarray(m.filter(ImageFilter.GaussianBlur(2.2)), float) / 255 + (np.asarray(n, float) / 255 - .5) * .34
mask = Image.fromarray((np.clip((a - .42) * 6, 0, 1) * 255).astype("u1")); mask = ImageChops.multiply(mask, m.filter(ImageFilter.MaxFilter(7)).point(lambda v: 255 if v > 40 else 0))
tone = np.asarray(im.convert("L"), float); tone = (tone - np.asarray(im.convert("L").filter(ImageFilter.GaussianBlur(26)), float)) * 1.1
ink = np.clip(np.array([246, 231, 198], float) + tone[..., None], 0, 255).astype("u1")
sh = Image.new("RGB", im.size, "#131A30"); im.paste(sh, (5, 7), mask.filter(ImageFilter.GaussianBlur(5)).point(lambda v: int(v * .7)))
im.paste(Image.fromarray(ink), (0, 0), mask)
im.resize((1800, 640), Image.LANCZOS).save(sys.argv[2], quality=88, optimize=True, progressive=True)
