"""Paints the README's banner: words lift off a book and become a murmuration, in the shape of a sound.

A digital painting made in Python, in an oil style. Needs the loose-painting skill's paint.py.
    uv run --with numpy --with scipy --with pillow python banner.py 2 painting.png    # then title.py
"""
import sys, os; sys.path.insert(0, os.path.expanduser("~/.claude/skills/loose-painting/scripts"))
import numpy as np
from paint import Canvas
W, H = 1800, 640
seed = int(sys.argv[1])
c = Canvas(W, H, scale=2, paper="#6E6A86", seed=seed, oil="impasto")
r = c.rng
# Sky, dusk: indigo above, through mauve and rose, to gold at the horizon.
bands = [(20, ["#1F2947", "#26325A", "#2C3A63"]), (105, ["#2B3862", "#38446F", "#434C78"]), (190, ["#4A5079", "#5E5A82", "#6B6088"]),
         (270, ["#7F6A8B", "#96758A", "#A97F88"]), (345, ["#BC8A84", "#CF9A80", "#D9A57F"]), (415, ["#E0AE7B", "#EABD80", "#F0C988"]), (475, ["#F2CF8E", "#EDBE76", "#F5D9A0"])]
for y, cols in bands:                                # an underpainting, so that no ground is left bare
    for k in range(20):
        x = -120 + k * 100; yy = y + r.normal(0, 8)
        c.oil([(x, yy), (x + 120, yy + r.normal(0, 6)), (x + 260, yy)], 118, cols[r.integers(len(cols))], body=.2)
for k in range(20):
    x = -120 + k * 100
    for y in (540, 590, 635): c.oil([(x, y), (x + 120, y + r.normal(0, 5)), (x + 260, y)], 84, ["#232B40", "#2C3246", "#1C2339"][r.integers(3)], body=.25)
for k in range(210):                                 # then broken strokes that follow the turning air
    x, y = r.uniform(-60, 1780), r.uniform(-10, 480)
    t = np.clip(np.searchsorted([60, 150, 230, 308, 380, 445], y + r.normal(0, 26)), 0, 6); cols = bands[t][1]
    a = -.16 * np.cos(x / 260) + r.normal(0, .1); l = r.uniform(70, 190)
    c.oil([(x, y), (x + l / 2 * np.cos(a), y + l / 2 * np.sin(a) - r.uniform(0, 7)), (x + l * np.cos(a), y + l * np.sin(a))], r.uniform(20, 46), cols[r.integers(len(cols))], body=.55)
# Broken light along the horizon and a few bars of cloud.
for k in range(26):
    x = r.uniform(300, 1750); y = 462 + r.normal(0, 16); l = r.uniform(60, 190)
    c.oil([(x, y), (x + l / 2, y + r.normal(0, 3)), (x + l, y + r.normal(0, 4))], r.uniform(10, 24), ["#FBE6B4", "#F7D491", "#F3B66B"][r.integers(3)], body=1.4)
for k in range(16):
    x = r.uniform(-20, 1700); y = r.uniform(300, 400); l = r.uniform(90, 260)
    c.oil([(x, y), (x + l / 2, y - 5), (x + l, y + r.normal(0, 5))], r.uniform(9, 20), ["#8B6D8C", "#C98F86", "#E7B58A", "#705F87"][r.integers(4)], body=.8)
# Far hills, then the near field.
for k in range(24):
    x = -60 + k * 82; y = 508 + 16 * np.sin(k * .55 + 1) + r.normal(0, 4)
    c.oil([(x, y), (x + 70, y - 6), (x + 140, y + 4)], r.uniform(30, 44), ["#54506F", "#4A4867", "#615A78"][r.integers(3)], body=.5)
for k in range(75):
    x = r.uniform(-60, 1800); y = r.uniform(548, 660)
    c.oil([(x, y), (x + 70, y - r.uniform(0, 12)), (x + 150, y + r.normal(0, 7))], r.uniform(26, 46), ["#1C2339", "#232B40", "#2C3246", "#363448", "#3F3A45"][r.integers(5)], body=.7)
def grass(n, y0, y1, h):
    for k in range(n):
        x = r.uniform(-20, 1820); y = r.uniform(y0, y1); l = r.uniform(.5, 1.2) * h; lean = 8 + 10 * np.sin(x / 140) + r.normal(0, 6)
        c.dry([(x, y), (x + lean * .3, y - l * .6), (x + lean, y - l)], r.uniform(2, 4.5), ["#7A6350", "#A97C4C", "#4C4654", "#D9A860", "#5C5560", "#39384C"][r.integers(6)], al=.95, load=1.2)
grass(420, 545, 650, 34)
# The open book, lying in the grass.
bx, by = 330, 548
for s in (-1, 1):
    for i in range(3):
        c.oil([(bx, by + 24 + i * 5), (bx + s * 80, by + 6 + i * 6), (bx + s * 172, by + 18 + i * 6)], 15, ["#6B3B2C", "#8A4A32", "#54301F"][i], body=1.2)
    for i in range(8):
        t = i / 7
        col = ["#EAD9B4", "#F7ECD0", "#FFF7E2", "#F3E2BC"][r.integers(4)] if s > 0 else ["#D9C7A6", "#EBDCBC", "#F5E8CB", "#C9B79C"][r.integers(4)]
        c.oil([(bx + s * 5, by - 34 + t * 46), (bx + s * (70 + 8 * t), by - 58 + t * 48), (bx + s * (142 + 22 * t), by - 44 + t * 50)], 15, col, body=1.8)
    for i in range(4):
        t = .15 + i * .22
        c.oil([(bx + s * 28, by - 42 + t * 48), (bx + s * 74, by - 55 + t * 50), (bx + s * (118 + 10 * (i % 2)), by - 47 + t * 50)], 3.4, "#6E6478", body=.5)
c.oil([(bx, by - 36), (bx + 1, by - 8), (bx, by + 18)], 6, "#7A5A46", body=.6)
# The murmuration: a ribbon that leaves the page thin, swells, folds and thins again.
key = np.array([(335, 505), (372, 432), (452, 366), (570, 330), (700, 322), (830, 262), (930, 168), (1070, 112), (1215, 152), (1300, 252), (1400, 306), (1530, 262), (1640, 168), (1735, 118)], float)
wid = np.array([4, 12, 22, 34, 46, 66, 84, 88, 78, 58, 66, 60, 38, 14], float)
u = np.linspace(0, len(key) - 1, 700)
def cr(a, u):
    i = np.clip(u.astype(int), 0, len(a) - 2); f = (u - i)[:, None] if a.ndim > 1 else u - i
    g = lambda j: a[np.clip(j, 0, len(a) - 1)]
    p0, p1, p2, p3 = g(i - 1), g(i), g(i + 1), g(i + 2)
    return .5 * (2 * p1 + (p2 - p0) * f + (2 * p0 - 5 * p1 + 4 * p2 - p3) * f ** 2 + (3 * p1 - p0 - 3 * p2 + p3) * f ** 3)
path, w = cr(key, u), cr(wid, u)
tan = np.gradient(path, axis=0); tan /= np.hypot(*tan.T)[:, None]; nor = np.stack([-tan[:, 1], tan[:, 0]], 1)
def bird(x, y, size, ang, col, body):
    f = r.uniform(.25, .8)
    a, b = np.array([np.cos(ang), np.sin(ang)]), np.array([-np.sin(ang), np.cos(ang)])
    p = np.array([x, y])
    for e in (-1, 1):                                # two wings, thin at the tips
        c.dry([p + a * size * .12 * e, p + a * size * .55 * e - b * size * f * .55, p + a * size * 1.15 * e - b * size * f * r.uniform(.1, .5)], max(1.8, size * .5), col, al=1, load=1.3, bristles=9)
dark = ["#141A2E", "#1A2138", "#222A45", "#10131F"]
n = 3000
for k in range(170):                                 # the body of the flock, scrubbed in thin
    i = r.integers(190, 660); q = path[i] + nor[i] * r.normal(.05, .28) * w[i]; d = tan[i] * r.uniform(16, 44)
    c.dry([q - d, q + r.normal(0, 3, 2), q + d], w[i] * r.uniform(.22, .5), ["#2A3150", "#3A3D5C", "#222A45"][r.integers(3)], al=.5, load=.5)
for k in range(n):
    i = min(699, int((.13 + .87 * r.beta(1.45, 1.0)) * 699)); v = r.normal(0, .47)
    # denser on the inner edge of each fold
    v += .22 * np.sin(u[i] * 1.3)
    q = path[i] + nor[i] * v * w[i] + r.normal(0, 3, 2)
    s = 3 + 6.5 * r.beta(1.4, 3) * (1.35 if u[i] < 2.5 else 1) * (1.15 - .25 * min(1, abs(v)))
    bird(q[0], q[1], s, r.normal(np.arctan2(tan[i, 1], tan[i, 0]) * .5, .55), dark[r.integers(4)], .8)
for k in range(90):                                  # stragglers
    i = r.integers(60, 699); v = r.choice([-1, 1]) * r.uniform(1.1, 2.0)
    q = path[i] + nor[i] * v * w[i]
    if 20 < q[1] < 470: bird(q[0], q[1], r.uniform(3, 6), r.normal(0, .6), dark[r.integers(3)], .7)
# The first of them, lifting off both pages, large and apart.
def near(x, y, size, ang, lift):
    a, b = np.array([np.cos(ang), np.sin(ang)]), np.array([np.sin(ang), -np.cos(ang)]); p = np.array([x, y])
    c.dry([p - a * size * .5, p + a * size * .1, p + a * size * .6], size * .3, dark[1], al=1, load=1.4, bristles=12)
    for e, q in ((-1, 1), (1, .8)):
        c.dry([p, p + a * size * .5 * e + b * size * lift * q, p + a * size * 1.25 * e + b * size * lift * .75 * q], size * .3, dark[r.integers(3)], al=1, load=1.4, bristles=12)
for x, y, z, g, l in [(262, 474, 15, -.25, .8), (412, 462, 14, -.5, .6), (330, 448, 17, -.35, .9), (298, 408, 13, -.6, .3), (384, 414, 15, -.45, .75), (452, 420, 11, -.2, .4), (360, 380, 12, -.5, .8), (428, 382, 13, -.35, .35), (482, 392, 10, -.3, .8), (410, 350, 10, -.4, .6), (470, 356, 11, -.3, .7), (232, 436, 10, -.1, .5), (520, 366, 9, -.2, .3), (446, 330, 8, -.4, .7), (500, 336, 9, -.3, .5)]:
    near(x + r.normal(0, 4), y + r.normal(0, 4), z, g, l)
grass(130, 610, 665, 50)
print(c.save(sys.argv[2]))
