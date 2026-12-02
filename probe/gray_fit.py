#!/usr/bin/env python3
"""Analysis of gray_campaign.sh results: start levels, response curves, and a
check of the level-is-state model the bw engine uses.

usage: gray_fit.py results.txt [more results.txt ...]   (runs with the same key are averaged)

Levels are black fractions (0 white .. 1 black). The rails' ladders ("white 0 b",
"black 0 w") give the curves C_b(k) and C_w(k). Level-is-state predicts that a
pixel at level L pushed k frames toward black lands at C_b(p + k), with p where
C_b(p) = L (likewise toward white). The check prints, per run, the rms of
measured minus predicted, and whether runs that start at about the same level
from opposite rails (history) land alike.
"""
import statistics as st
import sys


def load(paths):
    runs = {}
    for path in paths:
        for line in open(path):
            head, starts, ends = (part.split() for part in line.split("|"))
            key = (head[0], int(head[1]), head[2])
            runs.setdefault(key, []).append(([float(v) for v in starts], [float(v) for v in ends]))
    out = {}
    for key, reps in runs.items():
        starts = [st.mean(v) for v in zip(*(r[0] for r in reps))]
        ends = [st.mean(v) for v in zip(*(r[1] for r in reps))]
        out[key] = (starts, ends, len(reps))
    return out


def curve(runs, key, start_level):
    """Monotone rail curve: level after k = 0..20 frames."""
    _, ends, _ = runs[key]
    pts = [start_level] + ends
    up = key[2] == "b"
    for i in range(1, len(pts)):        # running max (toward black) or min (toward white)
        pts[i] = max(pts[i], pts[i - 1]) if up else min(pts[i], pts[i - 1])
    return pts


def position(c, level, up):
    """Fractional k at which rail curve c reaches `level`."""
    for k in range(1, len(c)):
        a, b = c[k - 1], c[k]
        if (up and b >= level) or (not up and b <= level):
            return k - 1 + ((level - a) / (b - a) if b != a else 0.0)
    return float(len(c) - 1)


def at(c, p):
    if p >= len(c) - 1:
        return c[-1]
    i = int(p)
    return c[i] + (c[i + 1] - c[i]) * (p - i)


def main(paths):
    runs = load(paths)
    white = st.mean(runs[("white", 0, "b")][0]) if ("white", 0, "b") in runs else 0.0
    black = st.mean(runs[("black", 0, "w")][0]) if ("black", 0, "w") in runs else 1.0
    cb = curve(runs, ("white", 0, "b"), white)
    cw = curve(runs, ("black", 0, "w"), black)
    print(f"rails: white {white:.3f}, black {black:.3f} (GC16 black = 1)")
    print("toward black from white:", " ".join(f"{v:.2f}" for v in cb))
    print("toward white from black:", " ".join(f"{v:.2f}" for v in cw))
    print("\nstart  A dir  L0 (sd)        model rms  end levels k=1,2,3,4,6,8,12,20")
    rows = []
    for (start, a, d), (starts, ends, n) in sorted(runs.items()):
        if a == 0:
            continue
        l0 = st.mean(starts)
        up = d == "b"
        c = cb if up else cw
        p = position(c, l0, up)
        pred = [at(c, p + k) for k in range(1, 21)]
        rms = (sum((m - q) ** 2 for m, q in zip(ends, pred)) / 20) ** 0.5
        rows.append((start, a, d, l0, rms))
        sel = " ".join(f"{ends[k - 1]:.2f}" for k in (1, 2, 3, 4, 6, 8, 12, 20))
        print(f"{start:5s} {a:2d}  {d}   {l0:.3f} ({st.pstdev(starts):.3f})  {rms:.3f}      {sel}   n={n}")
    print("\nhistory: same start level from opposite rails (|dL0| < 0.06), mean |end difference| per direction")
    for d in ("b", "w"):
        for s1, a1, d1, l1, _ in rows:
            if s1 != "white" or d1 != d:
                continue
            for s2, a2, d2, l2, _ in rows:
                if s2 == "black" and d2 == d and abs(l1 - l2) < 0.06:
                    e1, e2 = runs[(s1, a1, d)][1], runs[(s2, a2, d)][1]
                    diff = st.mean(abs(x - y) for x, y in zip(e1, e2))
                    print(f"  toward {d}: white+{a1} (L0 {l1:.2f}) vs black+{a2} (L0 {l2:.2f}): {diff:.3f}")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    main(sys.argv[1:])
