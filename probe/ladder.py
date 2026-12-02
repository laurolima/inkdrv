#!/usr/bin/env python3
"""Phase 2 pulse ladders: patch k gets exactly k drive frames.

usage:
  ladder.py build DIR [black|white]   DIR/ladder.wrf, ladder.cmds (inkprobe), ladder.fb (stock image)
  ladder.py read BEFORE.png AFTER.png  level per patch, 0 = start tone, 1 = full reference
  ladder.py saveh PHOTO.png OUT.json   register on PHOTO (markers only) for BK3_H

Screen (framebuffer, portrait 600x800):
  - ladder.fb, drawn by the stock driver (GC16): the patch area in the start tone,
    a white border,
    four 24 px black corner markers 30 px from the edges,
    and a 36x70 reference strip in the target tone beside every patch;
  - our waveform then drives only the 20 patches (70x70, 4x5 grid): patch k
    on row k, k frames toward the target, LUT 5, mode 0, 21 frames.
Each patch is read against the start-tone strip just above it and its own
reference strip, in the same photo, so uneven light and glare cancel.
Run with python3 -I (Pillow); uses kdc/cal-bk3/bk3cam.py.
"""
import itertools
import math
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
CAL = os.path.join(HERE, "..", "..", "kdc", "cal-bk3")
FRAMES, LUT = 21, 5
PATCH, REF, GAP, X0, Y0, DX, DY = 70, 36, 8, 40, 100, 130, 140   # REF wide enough to survive camera blur
MARKER = 24      # 30 px from the edges: nearer, they merge with the screen-edge shadow
MARKERS = [(30, 30), (546, 30), (30, 746), (546, 746)]
CENTERS = [(x + MARKER / 2, y + MARKER / 2) for x, y in MARKERS]   # TL TR BL BR
FB_STRIDE, FB_H = 608, 800


def patches():
    """(k, x, y) for k = 1..20, framebuffer coordinates."""
    return [(k, X0 + DX * ((k - 1) % 4), Y0 + DY * ((k - 1) // 4)) for k in range(1, 21)]


def ref_box(x, y):
    return x + PATCH + GAP, y, x + PATCH + GAP + REF, y + PATCH


def inner(box, dx, dy):
    x0, y0, x1, y1 = box
    return x0 + dx, y0 + dy, x1 - dx, y1 - dy


def start_box(x, y):
    return x, y - 30, x + PATCH, y - 10


def panel_rect(x, y, w, h):
    """Framebuffer rect -> panel rect (x = py, y = 599 - px; hw-facts P2)."""
    return y, 600 - x - w, h, w


AREA = (36, 64, 552, 740)    # patches, strips and references; outside stays white for the markers


def fb_image(start, target):
    img = bytearray([0xFF]) * (FB_STRIDE * FB_H)

    def rect(x0, y0, x1, y1, v):
        for y in range(y0, y1):
            img[y * FB_STRIDE + x0:y * FB_STRIDE + x1] = bytes([v]) * (x1 - x0)

    rect(*AREA, start)
    for x, y in MARKERS:
        rect(x, y, x + MARKER, y + MARKER, 0)
    for _, x, y in patches():
        rect(*ref_box(x, y), target)
    return img


def build(out_dir, drive):
    code, start, target = ("b", 0xFF, 0x00) if drive == "black" else ("w", 0x00, 0xFF)
    rows = {k: code * k + "0" * (FRAMES - k) for k in range(1, 21)}
    args = [sys.executable, "-I", os.path.join(HERE, "mkwfm.py"), os.path.join(out_dir, "ladder.wrf"), str(FRAMES)]
    subprocess.run(args + [f"{r:#x}={p}" for r, p in rows.items()], check=True, stdout=subprocess.DEVNULL)
    cmds = ["acquire wfm", f"fill a 0 0 800 600 {LUT << 10:x}"]
    for k, x, y in patches():
        cmds.append("fill a %d %d %d %d " % panel_rect(x, y, PATCH, PATCH) + f"{LUT << 10 | k:x}")
    cmds += ["wbaddr a a", "wr 1a0 0"]
    with open(os.path.join(out_dir, "ladder.cmds"), "w") as f:
        f.write("\n".join(cmds) + "\n")
    with open(os.path.join(out_dir, "ladder.fb"), "wb") as f:
        f.write(fb_image(start, target))
    print(f"{out_dir}: ladder.wrf, ladder.cmds, ladder.fb ({drive})")


def bright_span(counts, n):
    """First and last index where more than 40% of the n pixels are bright."""
    idx = [i for i, c in enumerate(counts) if c > 0.4 * n]
    return (idx[0], idx[-1]) if idx else (0, len(counts) - 1)


def corner_markers(crop):
    """Centres of the four corner markers in `crop` (TL, TR, BL, BR): per
    quadrant, the square blob darker than its 25 px surroundings that lies
    nearest the outer corner. Local contrast ignores glare and light falloff."""
    from PIL import ImageChops, ImageFilter

    small = crop.reduce(2)
    w, h = small.size
    con = ImageChops.subtract(small.filter(ImageFilter.BoxBlur(25)), small).load()
    cands = []
    for qx, qy in ((0, 0), (1, 0), (0, 1), (1, 1)):
        xs, ys = range(qx * w // 2, (qx + 1) * w // 2), range(qy * h // 2, (qy + 1) * h // 2)
        peak = max(con[x, y] for y in ys for x in xs)
        found = []
        for frac in (0.5, 0.35, 0.25, 0.15):     # weaker thresholds for glare-washed markers
            found = squares(con, xs, ys, frac * peak, (qx * w, qy * h), (w, h))[:6]
            if found:
                break
        if not found:
            raise RuntimeError(f"no marker in quadrant {qx},{qy}")
        cands.append(found)
    # Of the nearest candidates per corner, keep the set closest to a
    # parallelogram (TL + BR = TR + BL): a stray dark spot on the bezel isn't.
    # Of the near-parallelograms (perspective: within 5% of the size), the
    # largest: square patches inside the page can form parallelograms too,
    # but smaller ones.
    def err(q):
        return abs(q[0][0] + q[3][0] - q[1][0] - q[2][0]) + abs(q[0][1] + q[3][1] - q[1][1] - q[2][1])

    def area(q):   # TL TR BR BL shoelace
        p = (q[0], q[1], q[3], q[2])
        return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(p, p[1:] + p[:1]))) / 2

    # ... and with the markers' known proportions (width/height of their centres),
    # which a bezel corner or a cable in the frame doesn't share.
    want = (CENTERS[1][0] - CENTERS[0][0]) / (CENTERS[2][1] - CENTERS[0][1])

    def aspect_ok(q):
        w_, h_ = math.dist(q[0][:2], q[1][:2]), math.dist(q[0][:2], q[2][:2])
        return h_ > 0 and abs(w_ / h_ / want - 1) < 0.08

    sets = list(itertools.product(*cands))
    ok = [q for q in sets if err(q) <= 0.05 * math.sqrt(area(q)) * 2 and aspect_ok(q)] or sets
    best = max(ok, key=area)
    return [(x * 2, y * 2) for x, y, _ in best]


def squares(con, xs, ys, thr, corner, size):
    """Square-ish blobs above `thr`, nearest `corner` first, as (x, y, dist);
    blobs touching the image edge (the dark surround) are ignored."""
    from collections import deque

    dark = {(x, y) for y in ys for x in xs if con[x, y] > thr}
    out = []
    while dark:
        seed = dark.pop()
        blob, q = [seed], deque([seed])
        while q:
            x, y = q.popleft()
            for n in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
                if n in dark:
                    dark.discard(n)
                    blob.append(n)
                    q.append(n)
        bx, by = [p[0] for p in blob], [p[1] for p in blob]
        bw, bh = max(bx) - min(bx) + 1, max(by) - min(by) + 1
        edge = min(bx) == 0 or min(by) == 0 or max(bx) >= size[0] - 1 or max(by) >= size[1] - 1
        if edge or len(blob) < 20 or not 0.6 < bw / bh < 1.6 or len(blob) < 0.5 * bw * bh:
            continue
        cx, cy = sum(bx) / len(blob), sum(by) / len(blob)
        out.append((cx, cy, abs(cx - corner[0]) + abs(cy - corner[1])))
    return sorted(out, key=lambda b: b[2])


def homography(gray, bk3cam):
    """Markers searched inside the bright Kindle area, returned in full-photo coordinates.
    With BK3_H set (a file from `ladder.py saveh`), that fixed mapping is used
    instead: for a camera that doesn't move, registered once on a clean page."""
    if os.environ.get("BK3_H"):
        return bk3cam.load_h(os.environ["BK3_H"])
    small = gray.reduce(8)
    w, h = small.size
    px = small.load()
    thr = 0.6 * sorted(small.get_flattened_data())[int(0.98 * w * h)]
    cols = [sum(px[x, y] > thr for y in range(h)) for x in range(w)]
    rows = [sum(px[x, y] > thr for x in range(w)) for y in range(h)]
    (x0, x1), (y0, y1) = bright_span(cols, h), bright_span(rows, w)
    box = (max(0, x0 - 2) * 8, max(0, y0 - 2) * 8, min(w, x1 + 3) * 8, min(h, y1 + 3) * 8)
    pts = [(x + box[0], y + box[1]) for x, y in corner_markers(gray.crop(box))]
    if not is_rectangle(pts):
        # One corner taken by something else (a cable, a bezel edge): rebuild
        # each corner in turn from the other three (TL + BR = TR + BL), refine
        # it on the photo, and keep the first set that forms the rectangle.
        for i in range(4):
            j = (3 - i) if i in (0, 3) else (3 - i)        # the diagonal partner
            k, m = [c for c in range(4) if c not in (i, j)]
            guess = (pts[k][0] + pts[m][0] - pts[j][0], pts[k][1] + pts[m][1] - pts[j][1])
            trial = list(pts)
            trial[i] = guess
            if is_rectangle(trial):
                pts = trial
                break
    if not is_rectangle(pts):
        pts = from_two(gray, pts) or pts
    per_px = math.dist(pts[0], pts[1]) / math.dist(CENTERS[0], CENTERS[1])
    pts = [refine(gray, x, y, 0.75 * MARKER * per_px) for x, y in pts]
    return bk3cam.homography(CENTERS, pts)


def from_two(gray, pts):
    """Two corners right, two wrong (a case corner and a cable, say): for each
    pair, place the other two by the similarity those two define (shift,
    rotation, scale from the marker layout), refine them on the photo, and
    keep the first set that forms the marker rectangle."""
    c = [complex(*p) for p in CENTERS]
    for a, b in itertools.combinations(range(4), 2):
        pa, pb = complex(*pts[a]), complex(*pts[b])
        if pa == pb:
            continue
        per_px = abs(pb - pa) / abs(c[b] - c[a])
        if not (is_marker(gray, pts[a], per_px) and is_marker(gray, pts[b], per_px)):
            continue
        trial = list(pts)
        for k in range(4):
            if k not in (a, b):
                q = pa + (c[k] - c[a]) / (c[b] - c[a]) * (pb - pa)
                trial[k] = refine(gray, q.real, q.imag, 0.75 * MARKER * per_px)
        if is_rectangle(trial) and all(is_marker(gray, p, per_px) for p in trial):
            return trial
    return None


def is_marker(gray, p, per_px):
    """A marker at p: its middle clearly darker than the screen around it."""
    m, r = 0.3 * MARKER * per_px, 1.3 * MARKER * per_px
    x, y = p
    w, h = gray.size
    if not (r <= x < w - r and r <= y < h - r):
        return False

    def mean(box):
        return sum(gray.crop(tuple(int(v) for v in box)).get_flattened_data()) / max(1, int(box[2] - box[0]) * int(box[3] - box[1]))

    inside = mean((x - m, y - m, x + m, y + m))
    ring = [mean((x + dx - m, y + dy - m, x + dx + m, y + dy + m)) for dx, dy in ((r, 0), (-r, 0), (0, r), (0, -r))]
    return inside < 0.6 * min(ring)            # screen on every side: a case corner or cable has dark on one


def is_rectangle(pts, tol=0.08):
    """TL TR BL BR centres with the markers' proportions, opposite sides equal."""
    want = (CENTERS[1][0] - CENTERS[0][0]) / (CENTERS[2][1] - CENTERS[0][1])
    w, h = math.dist(pts[0], pts[1]), math.dist(pts[0], pts[2])
    return (h > 0 and abs(w / h / want - 1) <= tol and abs(math.dist(pts[2], pts[3]) / w - 1) <= tol
            and abs(math.dist(pts[1], pts[3]) / h - 1) <= tol)


def refine(gray, x, y, r):
    """Darkness-weighted centroid in a window of half-size r around (x, y),
    twice: blob centres jump with blur and threshold; this doesn't."""
    for _ in range(2):
        box = tuple(int(v) for v in (x - r, y - r, x + r, y + r))
        win = gray.crop(box)
        vals = sorted(win.get_flattened_data())
        thr = (vals[len(vals) * 9 // 10] + vals[len(vals) // 20]) / 2
        w, h = win.size
        px = win.load()
        sw = sx = sy = 0.0
        for j in range(h):
            for i in range(w):
                d = thr - px[i, j]
                if d > 0:
                    sw, sx, sy = sw + d, sx + d * i, sy + d * j
        if sw:
            x, y = box[0] + sx / sw, box[1] + sy / sw
    return x, y


def levels(photo, h, bk3cam):
    from PIL import Image

    wp = bk3cam.warp(Image.open(photo).convert("L"), h)
    out = []
    for k, x, y in patches():
        p = bk3cam.mean_box(wp, *inner((x, y, x + PATCH, y + PATCH), 12, 12))
        s = bk3cam.mean_box(wp, *inner(start_box(x, y), 12, 4))
        r = bk3cam.mean_box(wp, *inner(ref_box(x, y), 10, 12))
        out.append((k, (s - p) / (s - r) if s != r else 0.0, s, r))
    return out


def read(before, after):
    sys.path.insert(0, CAL)
    from PIL import Image
    import bk3cam

    h = homography(Image.open(before).convert("L"), bk3cam)
    for (k, lb, _, _), (_, la, s, r) in zip(levels(before, h, bk3cam), levels(after, h, bk3cam)):
        print(f"{k:2d} frames: level {la:5.3f}  (before {lb:+.3f}; start {s:5.1f} ref {r:5.1f})")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "build":
        build(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else "black")
    elif len(sys.argv) == 4 and sys.argv[1] == "saveh":
        sys.path.insert(0, CAL)
        from PIL import Image
        import bk3cam
        h = homography(Image.open(sys.argv[2]).convert("L"), bk3cam)
        c = [bk3cam.apply(h, x, y) for x, y in CENTERS]
        if not is_rectangle(c):
            sys.exit(f"saveh: markers found at {[tuple(round(v) for v in p) for p in c]} don't form the "
                     "marker rectangle (a cable or bezel edge taken for a marker?); not saved")
        bk3cam.save_h(sys.argv[3], h)
    elif len(sys.argv) == 4 and sys.argv[1] == "read":
        read(sys.argv[2], sys.argv[3])
    else:
        print(__doc__)
        sys.exit(2)
