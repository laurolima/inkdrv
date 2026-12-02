import sys, os
sys.path.insert(0, os.path.abspath('probe'))
import ladder, trail
sys.path.insert(0, ladder.CAL)
from PIL import Image, ImageFilter
import bk3cam
fast, clean = sys.argv[1], sys.argv[2]
gc, gf = Image.open(clean).convert("L"), Image.open(fast).convert("L")
h = ladder.homography(gc, bk3cam)
wc, wf = bk3cam.warp(gc, h, 1).crop(trail.AREA), bk3cam.warp(gf, h, 1).crop(trail.AREA)
page = sum(wc.get_flattened_data()) / (wc.size[0] * wc.size[1])
full = bk3cam.warp(gc, h, 1)
marks = sum(bk3cam.mean_box(full, x + 6, y + 6, x + ladder.MARKER - 6, y + ladder.MARKER - 6, scale=1) for x, y in ladder.MARKERS) / 4
contrast = page - marks   # signed: fast-clean > 0 means toward the markers' tone
c = list(wc.filter(ImageFilter.BoxBlur(4)).get_flattened_data()); f = list(wf.filter(ImageFilter.BoxBlur(4)).get_flattened_data())
d = sorted((cv - fv) / contrast for fv, cv in zip(f, c))   # + = residue toward the square's ink
n = len(d)
print(f"residue toward the square's ink (+), 9x9 blur: p1 {d[n//100]:+.3f} p10 {d[n//10]:+.3f} median {d[n//2]:+.3f} p90 {d[9*n//10]:+.3f} p99 {d[99*n//100]:+.3f}")
