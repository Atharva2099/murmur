"""Paints the Reader's banner, in ink: the icon's starling at night, and the flock its voice becomes.

Needs the ink-animation skill's inkanim, from this folder:
    inkanim night.py still night.png
"""
from pathlib import Path

icon = (Path(__file__).resolve().parents[2] / "reader/icon/starling.py").read_text()
exec(icon[: icon.index("def frame(p, t):")])  # its bird, book and song
SIZE = (1800, 560)


def frame(p, t):
    wide = [(-60, -60), (1860, -60), (1860, 620), (-60, 620)]
    p.wash(wide, NIGHT, 1.45, 0, 0, org=(0, 0), pool=.18, smooth=False)
    p.glow(470, 250, 420, 330, "", .28, True)
    p.wash(ring(470, 262, 196), OCH2, .75, .4, 4, org=(0, 0), pool=.3, lift=.98)
    g = np.random.default_rng(5)
    # hills, far to near, without lines
    for base, amp, col, d in ((452, 22, "#3C4766", .8), (486, 16, "#28314B", 1.0), (524, 10, "#1A2136", 1.2)):
        x = np.linspace(-60, 1860, 26); y = base + amp * np.sin(x / 210 + base) + g.normal(0, 3, 26)
        p.wash(np.vstack([np.c_[x, y], [(1860, 640), (-60, 640)]]), col, d, .3, 2, lift=.96, pool=.2)
    for _ in range(46):
        x, y = g.uniform(700, 1780), g.uniform(20, 330)
        p.wash(ring(x, y, g.uniform(1.2, 2.8)), WARM, .3, 0, 0, lift=1)
    # the murmuration: the shape of a sound, leaving the beak
    u = g.beta(1.15, 1.0, 620); x = 860 + 880 * u
    wave = 214 + 74 * np.sin(u * 9.2 + .5) * (.35 + u) ; wide_ = 14 + 60 * np.sin(np.pi * np.clip(u, .02, .98)) ** .8
    y = wave + g.normal(0, .42, 620) * wide_
    birds = []
    for a, b in zip(x, y):
        s = 4 + 8 * g.beta(1.5, 3); f = g.uniform(.3, .9); tilt = g.normal(-.1, .4); co, si = np.cos(tilt), np.sin(tilt)
        q = [(-1.2, -.5 * f), (-.5, -.75 * f), (0, 0), (.5, -.75 * f), (1.2, -.45 * f)]
        birds.append(([(a + s * (i * co - j * si), b + s * (i * si + j * co)) for i, j in q], s * .42))
    p.ink(birds, OCH2, .92)
    # book and bird, as in the icon, on the near hill
    def put(q, xy, z):
        p.z = z; p.cam = P(q, float) - (P(xy, float) - P([900, 280], float)) / z
    k = .60
    put((512, 790), (470, 500), k); book(p, 512, 742, 326, 120)
    put((512, 772), (443, 489), k * .96); starling(p)
    put((512, 790), (470, 500), k); song(p, 640, 330, ((108, .5, .85), (147, .58, 1), (186, .6, 1)), 19, VERM)
    put((900, 280), (900, 280), 1)
