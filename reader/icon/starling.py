"""Paints Murmur Reader's logo: a starling (a flock of them is a murmuration) reading a book aloud.

Needs the ink-animation skill's `inkanim`. From this folder, to a new file each time:

    WHICH=n  inkanim starling.py still night.png          # and scale it to 1024
    WHICH=ns inkanim starling.py still night-small.png    # bolder and plainer, for 32 pixels and less

`a` and `as` are the same by day. Then run icon.py.
"""
import os
from ink import *
SIZE = (1024, 1024)
W = os.environ.get("WHICH", "n")
r = np.random.default_rng(11)
NIGHT = "#2E3852"
full = [(-40, -40), (1064, -40), (1064, 1064), (-40, 1064)]

def book(p, cx, y, w, h, lines=3, k=1.0):
    """An open book lying flat: far edge at y, near edge at y + h."""
    for s in (-1, 1):
        far = spline([(cx, y + .16 * h), (cx + s * .22 * w, y - .06 * h), (cx + s * .52 * w, y - .02 * h), (cx + s * .84 * w, y + .06 * h)], 10)
        near = spline([(cx, y + h), (cx + s * .26 * w, y + .78 * h), (cx + s * .62 * w, y + .80 * h), (cx + s * w, y + .90 * h)], 10)
        under = near + (0, .15 * h)
        p.wash(np.vstack([near, under[::-1]]), OCH, 1.0, .7, 1, lift=.96, smooth=False)
        p.wash(np.vstack([far, near[::-1]]), WARM, .55, .5, 1, lift=.98, pool=.4, smooth=False)
        p.wash(np.vstack([far[:9], near[:9][::-1]]), IND2, .45, 0, 2, smooth=False)
        p.ink([(far[::3], 6 * k), (near[::3], 8 * k), (under[::3], 9 * k), ([far[-1], (far[-1] + near[-1]) / 2, near[-1]], 6 * k)], al=.92)
        p.ink([([far[int(a * 30)] * (1 - q) + near[int(a * 30)] * q for a in np.linspace(.26, b, 5)], 7 * k) for q, b in zip(np.linspace(.26, .78, lines), (.88, .92, .7, .9))], IND, .62)
    p.ink([([(cx, y + .16 * h), (cx + 2, y + .6 * h), (cx, y + h * 1.12)], 8 * k)], al=.9)

def starling(p, small=False):
    body = [(640, 312), (606, 272), (556, 262), (508, 292), (462, 356), (408, 448), (360, 548), (292, 664), (262, 716), (306, 722), (378, 660), (446, 672), (532, 662), (604, 610), (648, 526), (660, 440), (652, 372)]
    if W[0] == "n":
        o = closed(body, 8); m = o.mean(0); g = np.gradient(o, axis=0); g /= np.hypot(*g.T)[:, None]; nn = np.stack([g[:, 1], -g[:, 0]], 1)
        if ((o + nn - m) ** 2).sum() < ((o - m) ** 2).sum(): nn = -nn
        p.wash((o + nn * (15 if small else 9))[::4], OCH2, .75, .2, .8, lift=.98)
    B = "#E9A92E"; k = 1.5 if small else 1
    up, lo = [(626, 288), (700, 254), (800, 214), (734, 288), (648, 336)], [(644, 338), (706, 346), (770, 372), (700, 388), (642, 382)]
    for q in (up, lo): p.wash(q, B, 1.35, .5, .5, lift=.98, pool=.3, smooth=False)
    p.ink([([up[0], up[1], up[2]], 8 * k), ([up[2], up[3], up[4]], 7 * k), (lo[:3], 6 * k), (lo[2:], 8 * k)], smooth=False)
    p.ink([([(494, 660), (500, 710), (492, 772)], 11), ([(556, 646), (566, 706), (562, 768)], 11)] + [([(x, y), (x + d, y + 12)], 8) for x, y in ((492, 768), (562, 764)) for d in (-26, 14, 36)], "#5B3A2A", .95)
    p.wash(body, NIGHT, 1.35, .5, 1.5, lift=.97, pool=.25)
    if small:
        p.wash([(566, 420), (500, 414), (440, 478), (384, 574), (312, 688), (396, 654), (490, 606), (560, 540), (588, 474)], INK, .9, 0, 1, pool=.2)
        p.wash(ring(598, 316, 24), WARM, .2, 0, 0, lift=1); p.wash(ring(602, 316, 13), INK, 2.4, 0, 0); return
    wing = [(566, 420), (500, 414), (440, 478), (384, 574), (312, 688), (396, 654), (490, 606), (560, 540), (588, 474)]
    p.wash(wing, INK, .75, .7, 1, pool=.25)
    p.ink([([(560, 540), (480, 606), (392, 656), (314, 690)], 6), ([(520, 520), (450, 590), (372, 650)], 4), ([(486, 494), (424, 568), (356, 642)], 4)], OCH2, .8)
    o = closed(body, 8); p.ink([(o[6:60:4], 9), (o[70:128:4], 8)], al=.95)
    # a starling's winter spots
    for x, y in [(616, 420), (636, 470), (606, 486), (628, 530), (594, 548), (606, 584), (566, 590), (560, 626), (520, 640), (622, 380), (590, 392), (536, 330), (500, 372), (560, 364), (470, 410), (530, 384)]:
        a = r.uniform(.8, 1.2); p.wash([(x, y - 11 * a), (x + 8 * a, y + 5 * a), (x, y + 10 * a), (x - 8 * a, y + 5 * a)], OCH2, .8, .2, .4, lift=.97)
    p.wash(ring(601, 314, 16.5), OCH2, 1.1, 0, 0, lift=.9); p.wash(ring(602, 314, 13.5), INK, 2.6, 0, 0, lift=.9); p.wash(ring(607, 308, 4.5), WARM, .1, 0, 0, lift=1)

def view(p, x, y, z):
    """Moves and scales what is painted next: (512, 512) lands on (x, y)."""
    p.z = z; p.cam = P([512, 512], float) - (P([x, y], float) - 512) / z

def song(p, x, y, radii, w, col):
    p.ink([([(x + R * np.cos(a), y + R * np.sin(a)) for a in np.linspace(-h, h, 9)], w * q) for R, h, q in radii], col, .97, ends=.35)

def frame(p, t):
    if W in ("a", "n", "as", "ns"):
        small, night = W[-1] == "s", W[0] == "n"
        if night:
            p.wash(full, NIGHT, 1.45, 0, 0, org=(0, 0), pool=.15, smooth=False)
            p.glow(480, 470, 380, 360, "", .30, True); p.wash(ring(470, 448, 296), OCH2, .75, .4, 5, org=(0, 0), pool=.3, lift=.98)
        else:
            p.wash(full, "#D9C9A0", .55, 0, 0, org=(0, 0), pool=.25, smooth=False)
            p.wash(ring(500, 424, 262), "#DE9A52", .72, .4, 5, org=(0, 0), pool=.35, lift=.9)
        if small:
            view(p, 512, 520, 1.1); book(p, 512, 730, 330, 140, 0, 2.2); view(p, 482, 500, 1.12); starling(p, True); view(p, 512, 512, 1)
            song(p, 700, 318, ((150, .62, 1),), 44, VERM)
        else:
            book(p, 512, 742, 326, 120); view(p, 470, 528, .96); starling(p); view(p, 512, 512, 1)
            song(p, 668, 330, ((108, .5, .85), (147, .58, 1), (186, .6, 1)), 19, VERM)
