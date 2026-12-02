#!/usr/bin/env python3
"""Phase 5 gray response: from a start gray, k frames (1..20) toward black or white.

usage:
  gray_ladder.py build DIR                 DIR/gray.wrf (all rows), DIR/page.fb (ladder.py's
                                           black page: white ground, black reference strips)
  gray_ladder.py cmds DIR PHASE [ARGS]     inkprobe commands for one phase, to stdout:
      black                                  every patch: full push to black (28 frames)
      set white|black A                      every patch: A frames from that rail's start
                                             (from white: A black frames; from black: A white)
      test b|w                               patch k: k frames toward black / white
      items D:K x20                          patch k: its own push (D b/w, K frames; -:0 holds)
  gray_ladder.py read PHOTO                levels of the 20 patches (0 white .. 1 black),
                                           each against its own white surround and black strip

One run (gray_campaign.sh): stock GC16 of page.fb; [black]; [set]; photo 1 (start
levels); test; photo 2 (end levels). The probe borrows the EPDC at 40 MHz (136 Hz,
7.36 ms frames; inkdrv's are 7.45 ms) with the stock VSCAN, so nothing shifts.
Run with python3 -I (Pillow); BK3_H for a fixed camera registration.
"""
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ladder  # noqa: E402

FRAMES = 31                     # longest row: 28-frame black + hold tail
LUT = 5
ROW_TEST = {"b": 0x100, "w": 0x140}         # + k, k = 1..30
ROW_SET = {"white": 0x180, "black": 0x1C0}  # + A: A frames away from that rail
ROW_BLACK = 0x200                           # full push to black
FULL_BLACK = 28


def rows():
    out = {}
    for d, base in ROW_TEST.items():
        for k in range(1, FRAMES):
            out[base + k] = d * k
    for start, base in ROW_SET.items():
        code = "b" if start == "white" else "w"
        for a in range(1, 31):
            out[base + a] = code * a
    out[ROW_BLACK] = "b" * FULL_BLACK
    return {r: p + "0" * (FRAMES - len(p)) for r, p in out.items()}


def build(d):
    os.makedirs(d, exist_ok=True)
    args = [sys.executable, "-I", os.path.join(ladder.HERE, "mkwfm.py"), os.path.join(d, "gray.wrf"), str(FRAMES)]
    subprocess.run(args + [f"{r:#x}={p}" for r, p in rows().items()], check=True, stdout=subprocess.DEVNULL)
    with open(os.path.join(d, "page.fb"), "wb") as f:
        f.write(ladder.fb_image(0xFF, 0x00))
    print(f"{d}: gray.wrf ({len(rows())} rows, {FRAMES} frames), page.fb")


def cmds(phase, args):
    if phase == "black":
        row_of = lambda k: ROW_BLACK                     # noqa: E731
    elif phase == "set":
        start, a = args[0], int(args[1])
        row_of = lambda k: ROW_SET[start] + a            # noqa: E731
    elif phase == "test":
        row_of = lambda k: ROW_TEST[args[0]] + k         # noqa: E731
    elif phase == "items":                               # 20 x "D:K" (D b/w, K frames; "-:0" holds)
        items = [a.split(":") for a in args]
        row_of = lambda k: 0 if items[k - 1][0] == "-" else ROW_TEST[items[k - 1][0]] + int(items[k - 1][1])  # noqa: E731
    else:
        sys.exit(__doc__)
    out = ["acquire wfm", f"fill a 0 0 800 600 {LUT << 10:x}"]
    for k, x, y in ladder.patches():
        out.append("fill a %d %d %d %d " % ladder.panel_rect(x, y, ladder.PATCH, ladder.PATCH) + f"{LUT << 10 | row_of(k):x}")
    out += ["wbaddr a a", "wr 1a0 0", "clk 40000000", f"start {LUT} 0 0 0 800 600", "frames 8", "wait 3000"]
    print("\n".join(out))


def read(photo):
    sys.path.insert(0, ladder.CAL)
    from PIL import Image
    import bk3cam

    h = ladder.homography(Image.open(photo).convert("L"), bk3cam)
    print(" ".join(f"{lv:.4f}" for _, lv, _, _ in ladder.levels(photo, h, bk3cam)))


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        build(sys.argv[2])
    elif len(sys.argv) >= 4 and sys.argv[1] == "cmds":
        cmds(sys.argv[3], sys.argv[4:])
    elif len(sys.argv) == 3 and sys.argv[1] == "read":
        read(sys.argv[2])
    else:
        sys.exit(__doc__)
