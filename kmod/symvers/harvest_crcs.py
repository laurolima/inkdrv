#!/usr/bin/env python3
"""Harvest symbol CRCs from the __versions sections of 32-bit ARM .ko files.

Prints Module.symvers lines (crc, symbol, vmlinux, EXPORT_SYMBOL) and fails
if two modules disagree on a symbol's CRC.
"""
import struct
import sys
from pathlib import Path


def sections(data):
    shoff, = struct.unpack_from("<I", data, 0x20)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    hdrs = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
    strtab = hdrs[shstrndx]
    for h in hdrs:
        name_off = strtab[4] + h[0]
        name = data[name_off:data.index(b"\0", name_off)].decode()
        yield name, data[h[4]:h[4] + h[5]]


def versions(path):
    data = path.read_bytes()
    for name, body in sections(data):
        if name == "__versions":
            for off in range(0, len(body), 64):
                crc, = struct.unpack_from("<I", body, off)
                sym = body[off + 4:off + 64].split(b"\0", 1)[0].decode()
                yield sym, crc


def main(root):
    crcs = {}
    for ko in sorted(Path(root).rglob("*.ko")):
        for sym, crc in versions(ko):
            if crcs.setdefault(sym, crc) != crc:
                sys.exit(f"CRC conflict for {sym} in {ko}")
    for sym, crc in sorted(crcs.items()):
        print(f"0x{crc:08x}\t{sym}\tvmlinux\tEXPORT_SYMBOL")


if __name__ == "__main__":
    main(sys.argv[1])
