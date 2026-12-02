#!/usr/bin/env python3
"""Camera focus/stability check: stripe gratings between the ladder.py markers.

usage:
  focus.py build OUT.fb            white page, corner markers, gratings
  focus.py read PHOTO [PHOTO ...]  sharpness per grating; drift between photos

Gratings are 1-px-exact stripes of period 2, 4 and 8 px (vertical and
horizontal) at the top, middle and bottom of the screen. Sharpness is the
fundamental's amplitude in the photo over that of an ideal square wave
between the page's white and the markers' black: 1 = perfect, 0 = gone.
Drift: marker positions (screen px) and white level, against the first photo.
Run with python3 -I (Pillow); set BK3_ROTATE to match the stream's rotation.
"""
import cmath
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ladder  # noqa: E402

G = 64                                   # grating size, fb px
PERIODS = (2, 4, 8)
ROWS = {"top": 120, "mid": 368, "bot": 616}
COLS = (100, 180, 260, 340, 420)          # x of: V2 V4 V8 H2 H4 (H8 skipped: room)
KINDS = [("V", 2), ("V", 4), ("V", 8), ("H", 2), ("H", 4)]
SCALE = 4
BLACK = (510, 368)                       # solid black reference patch
WHITE = (20, 200, 80, 600)               # blank strip left of the gratings


def gratings():
    for row, y in ROWS.items():
        for (kind, p), x in zip(KINDS, COLS):
            yield row, kind, p, x, y


def build(out):
    img = bytearray([0xFF]) * (ladder.FB_STRIDE * ladder.FB_H)
    for x, y in ladder.MARKERS:
        for yy in range(y, y + ladder.MARKER):
            img[yy * ladder.FB_STRIDE + x:yy * ladder.FB_STRIDE + x + ladder.MARKER] = bytes(ladder.MARKER)
    for _, kind, p, x0, y0 in gratings():
        for yy in range(y0, y0 + G):
            for xx in range(x0, x0 + G):
                t = (xx - x0) if kind == "V" else (yy - y0)
                if t % p < p // 2:
                    img[yy * ladder.FB_STRIDE + xx] = 0
    bx, by = BLACK
    for yy in range(by, by + G):
        img[yy * ladder.FB_STRIDE + bx:yy * ladder.FB_STRIDE + bx + G] = bytes(G)
    with open(out, "wb") as f:
        f.write(img)


def amplitude(profile, period):
    n = len(profile) - len(profile) % period   # whole periods only
    s = sum(v * cmath.exp(-2j * math.pi * i / period) for i, v in enumerate(profile[:n]))
    return 2 * abs(s) / n


def read(photos):
    sys.path.insert(0, ladder.CAL)
    from PIL import Image
    import bk3cam

    first = None
    for path in photos:
        gray = Image.open(path).convert("L")
        h = ladder.homography(gray, bk3cam)
        w = bk3cam.warp(gray, h, SCALE)
        px = w.load()
        white = bk3cam.mean_box(w, *WHITE, scale=SCALE)
        black = bk3cam.mean_box(w, BLACK[0] + 12, BLACK[1] + 12, BLACK[0] + G - 12, BLACK[1] + G - 12, scale=SCALE)
        ideal = (white - black) * 2 / math.pi
        res = {}
        for row, kind, p, x0, y0 in gratings():
            a, b = (x0 + 4) * SCALE, (x0 + G - 4) * SCALE
            c, d = (y0 + 4) * SCALE, (y0 + G - 4) * SCALE
            if kind == "V":
                prof = [sum(px[x, y] for y in range(c, d)) / (d - c) for x in range(a, b)]
            else:
                prof = [sum(px[x, y] for x in range(a, b)) / (b - a) for y in range(c, d)]
            res[(row, kind, p)] = amplitude(prof, p * SCALE) / max(ideal, 1.0)
        corners = [bk3cam.apply(h, cx, cy) for cx, cy in ladder.CENTERS]
        line = " ".join(f"{row}:" + ",".join(f"{k}{p}={res[(row, k, p)]:.2f}" for k, p in KINDS) for row in ROWS)
        print(f"{os.path.basename(path)}: white {white:.1f} black {black:.1f}  {line}")
        if first is None:
            first = (corners, white, h)
        else:
            # marker shift in screen px: map photo corners back through the first homography's scale
            per_px = math.dist(first[0][0], first[0][1]) / math.dist(ladder.CENTERS[0], ladder.CENTERS[1])
            shift = max(math.dist(a, b) for a, b in zip(first[0], corners)) / per_px
            print(f"   drift vs first: markers {shift:.2f} screen px, white {white - first[1]:+.1f}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        build(sys.argv[2])
    elif len(sys.argv) >= 3 and sys.argv[1] == "read":
        read(sys.argv[2:])
    else:
        sys.exit(__doc__)
