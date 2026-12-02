#!/usr/bin/env python3
"""Trail measurement: what fast drive leaves behind, against a stock GC16
redraw of the same page.

usage:
  trail.py build OUT.fb [black]      white page + the ladder.py corner markers
                                     (black: black page, white markers; run
                                     `inkctl demo 10 255` for a white square)
  trail.py read FAST.png CLEAN.png [DIFF.png]

FAST: photo after inkdrv drew and erased moving content; CLEAN: photo after a
stock GC16 refresh of the same page. Differences are reported in units of the
local white-to-black contrast (markers), inside the screen area away from the
markers; DIFF.png maps them (x4).
Run with python3 -I (Pillow); uses kdc/cal-bk3/bk3cam.py via ladder.py.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ladder  # noqa: E402

AREA = (60, 60, 540, 740)    # measured region: clear of the markers


def build(out, page=0xFF):
    img = bytearray([page]) * (ladder.FB_STRIDE * ladder.FB_H)
    for x, y in ladder.MARKERS:
        for yy in range(y, y + ladder.MARKER):
            img[yy * ladder.FB_STRIDE + x:yy * ladder.FB_STRIDE + x + ladder.MARKER] = bytes([0xFF - page]) * ladder.MARKER
    with open(out, "wb") as f:
        f.write(img)


def read(fast, clean, diff_out=None):
    sys.path.insert(0, ladder.CAL)
    from PIL import Image, ImageChops
    import bk3cam

    gc, gf = Image.open(clean).convert("L"), Image.open(fast).convert("L")
    h = ladder.homography(gc, bk3cam)
    wc, wf = bk3cam.warp(gc, h, 1), bk3cam.warp(gf, h, 1)
    white = bk3cam.mean_box(wc, *AREA, scale=1)
    black = sum(bk3cam.mean_box(wc, x + 6, y + 6, x + ladder.MARKER - 6, y + ladder.MARKER - 6, scale=1)
                for x, y in ladder.MARKERS) / 4
    contrast = max(abs(white - black), 1.0)   # page minus markers: either polarity
    d = ImageChops.difference(wc.crop(AREA), wf.crop(AREA))
    hist = d.histogram()
    n = sum(hist)
    mean = sum(i * c for i, c in enumerate(hist)) / n / contrast

    def frac(level):
        return sum(c for i, c in enumerate(hist) if i > level * contrast) / n

    print(f"page {white:.1f} markers {black:.1f}: mean |diff| {mean:.3f} of full contrast; "
          f"pixels off by >5% {frac(0.05):.2%}, >10% {frac(0.10):.2%}, >20% {frac(0.20):.2%}")
    if diff_out:
        d.point(lambda v: min(255, 4 * v)).save(diff_out)


if __name__ == "__main__":
    if len(sys.argv) in (3, 4) and sys.argv[1] == "build":
        build(sys.argv[2], 0x00 if sys.argv[3:] == ["black"] else 0xFF)
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "read":
        read(*sys.argv[2:])
    else:
        print(__doc__)
        sys.exit(2)
