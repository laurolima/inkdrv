#!/usr/bin/env python3
"""Builds a minimal .wrf for probe P16: one mode, every temperature band
pointing at one phase block, and explicit rows.

usage: mkwfm.py OUT.wrf FRAMES ROW=PATTERN ...
  PATTERN is one character per frame: 0 hold, b black (1), w white (2).
  e.g. mkwfm.py p16.wrf 6 0x00f=bbbbb0 0x0f0=wwwww0

The data section starts 64-byte aligned: 48-byte header + 15 TRT bytes + 1.
"""
import struct
import sys

TEMPS = 15                      # trc = 14 -> data offset 64
CODES = {"0": 0, "b": 1, "w": 2}


def frames(n, rows):
    out = [bytearray(512) for _ in range(n)]
    for row, pat in rows.items():
        if len(pat) != n:
            sys.exit(f"row {row:#x}: pattern has {len(pat)} frames, want {n}")
        for f, ch in enumerate(pat):
            byte, shift = row >> 1, 4 * (row & 1)
            out[f][byte] |= CODES[ch] << shift
    if any(out[-1]):
        sys.exit("last frame must hold everywhere")
    return out


def build(n, rows):
    hdr = bytearray(48)
    hdr[36], hdr[37], hdr[38], hdr[39] = 1, 0, TEMPS - 1, 0     # luts, mc, trc, adv
    trt = bytes(range(0, 3 * TEMPS, 3))
    mode_table = struct.pack("<Q", 8)
    temp_table = struct.pack(f"<{TEMPS}Q", *([8 + 8 * TEMPS] * TEMPS))
    phase = struct.pack("<Q", n) + b"".join(frames(n, rows))
    return bytes(hdr) + trt + b"\0" + mode_table + temp_table + phase


def main(argv):
    out, n = argv[1], int(argv[2])
    rows = {int(k, 0): v for k, v in (a.split("=") for a in argv[3:])}
    data = build(n, rows)
    assert 48 + TEMPS + 1 == 64
    open(out, "wb").write(data)
    print(f"{out}: {len(data)} bytes, {n} frames, rows {', '.join(hex(r) for r in rows)}")


if __name__ == "__main__":
    main(sys.argv)
