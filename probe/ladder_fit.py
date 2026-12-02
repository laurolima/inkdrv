#!/usr/bin/env python3
"""Push curves from two runs of each 136 Hz ladder (ladder.py read output).

usage: ladder_fit.py DIR   (DIR holds black1.txt black2.txt white1.txt white2.txt)
Levels are corrected for blur bleed, (after - before) / (1 - before), averaged,
made monotone, normalized to where the full push (12 / 14 frames) lands, and
printed as 0..255 tables for core/src/seq.rs. Hand-edit flat steps to strictly
rising before use (seq.rs test curves_rise_strictly_until_full).
"""
import re, sys
C = sys.argv[1]   # dir with black1/2.txt, white1/2.txt from ladder.py read
def load(p):
    out = {}
    for line in open(p):
        m = re.match(r"\s*(\d+) frames: level\s+(-?[\d.]+)\s+\(before ([+-][\d.]+)", line)
        if m:
            k, a, b = int(m[1]), float(m[2]), float(m[3])
            out[k] = (a - b) / (1 - b)
    return out
def pava(y):  # monotone non-decreasing least squares
    blocks = [[v, 1] for v in y]
    i = 0
    while i < len(blocks) - 1:
        if blocks[i][0] > blocks[i + 1][0]:
            v = (blocks[i][0] * blocks[i][1] + blocks[i + 1][0] * blocks[i + 1][1]) / (blocks[i][1] + blocks[i + 1][1])
            blocks[i:i + 2] = [[v, blocks[i][1] + blocks[i + 1][1]]]
            i = max(i - 1, 0)
        else:
            i += 1
    return [v for v, n in blocks for _ in range(n)]
old = {"black": [0, 3, 17, 40, 66, 126, 154, 195, 205, 235, 250, 255, 255, 255, 255, 255],
       "white": [0, 5, 25, 65, 100, 135, 166, 180, 207, 215, 225, 238, 245, 255, 255, 255]}
for d, full in (("black", 12), ("white", 14)):
    r1, r2 = load(f"{C}/{d}1.txt"), load(f"{C}/{d}2.txt")
    avg = [max(0.0, (r1[k] + r2[k]) / 2) for k in range(1, 21)]
    mono = pava(avg)
    plateau = sum(mono[11:]) / len(mono[11:])           # k = 12..20
    ref = mono[full - 1]
    tab = [0] + [min(255, round(255 * v / ref)) for v in mono[:15]]
    print(f"{d}: corrected avg  " + " ".join(f"{v:.3f}" for v in avg))
    print(f"{d}: spread r1-r2   " + " ".join(f"{r1[k]-r2[k]:+.3f}" for k in range(1, 21)))
    print(f"{d}: at full push ({full}) {ref:.3f}, at 15 {mono[14]:.3f}, plateau k12-20 {plateau:.3f}, k20 {mono[19]:.3f}")
    print(f"{d}: new table {tab}")
    print(f"{d}: old table {old[d]}")
