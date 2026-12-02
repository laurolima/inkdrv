#!/usr/bin/env python3
"""Phase 5 step 2: the 8-tone gray library, designed from the step 1 model.

usage:
  gray_lib.py design RESULTS.txt [...]        table of all transitions, predicted landings;
                                              writes docs/phase5/gray-lib.json
  gray_lib.py runs LIB.json                   validation runs, one per line:
                                              NAME SETUP(rail dir k) | 20 patch (dir k target) items
  gray_lib.py check LIB.json validate.txt     measured landings (gray_validate.sh) vs targets
  gray_lib.py refine LIB.json validate.txt    one correction round from those measurements
  gray_lib.py rust LIB.json OUT.rs            the library as Rust data (core/src/gray_data.rs)

Levels are black fractions (0 white .. 1 black) on the camera scale of step 1.
Tones 0 (white) .. 7 (black) are evenly spaced between the measured rails.
A gray is a settled state (tone, approach): the direction of the push that made
it, b (toward black) or w. Model (step 1): a push in direction d from a gray at
level L lands at C_d(p + max(0, k - DT[approach][d])), with p where C_d(p) = L,
C_b / C_w the rail ladders. Rails start from rest on their own curve (no extra
dead time). Pushes to a rail are full (28 frames to black, 24 to white).
"""
import json
import os
import statistics as st
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import gray_fit as gf  # noqa: E402

TONES = 8
FULL = {"b": 28, "w": 24}
MAX_K = 30
DT = {("b", "b"): 1.75, ("b", "w"): 0.0, ("w", "b"): 1.0, ("w", "w"): 0.5}   # (approach, push)
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "docs", "phase5", "gray-lib.json")


def model(paths):
    runs = gf.load(paths)
    white = st.mean(runs[("white", 0, "b")][0])
    black = st.mean(runs[("black", 0, "w")][0])
    return {
        "white": white, "black": black,
        "b": gf.curve(runs, ("white", 0, "b"), white),
        "w": gf.curve(runs, ("black", 0, "w"), black),
    }


def levels(m):
    return [m["white"] + t / (TONES - 1) * (m["black"] - m["white"]) for t in range(TONES)]


def land(m, level, approach, d, k):
    """Predicted level after a k-frame push in direction d from a settled gray."""
    c = m[d]
    if approach is None:                     # a rail at rest: its own curve
        return gf.at(c, k)
    p = gf.position(c, level, d == "b")
    return gf.at(c, p + max(0.0, k - DT[(approach, d)]))


def plan(m, tl, start, target):
    """(dir, frames, predicted) for tone `start` = (tone, approach) -> tone `target`."""
    t, approach = start
    d = "b" if target > t else "w"
    if target in (0, TONES - 1):
        k = FULL[d]
        return d, k, land(m, tl[t], approach, d, k)
    best = min(range(1, MAX_K + 1), key=lambda k: abs(land(m, tl[t], approach, d, k) - tl[target]))
    return d, best, land(m, tl[t], approach, d, best)


def starts():
    """Settled states: the rails, and every gray in both approaches."""
    out = [(0, None), (TONES - 1, None)]
    for t in range(1, TONES - 1):
        out += [(t, "b"), (t, "w")]
    return out


def design(paths):
    m = model(paths)
    tl = levels(m)
    step = tl[1] - tl[0]
    print("tone levels:", " ".join(f"{v:.3f}" for v in tl), f"(step {step:.3f})")
    table, errs = {}, []
    print("\nfrom (tone, approach) -> each target: dir frames (predicted error in tones)")
    for s in starts():
        row = []
        for u in range(TONES):
            if u == s[0]:
                row.append("   .     ")
                continue
            d, k, pred = plan(m, tl, s, u)
            e = (pred - tl[u]) / step
            errs.append(e)
            table[f"{s[0]}{s[1] or 'r'}>{u}"] = {"dir": d, "frames": k, "pred": pred, "err_tones": e}
            row.append(f"{d}{k:2d} ({e:+.2f})")
        print(f"  {s[0]}{s[1] or 'r'}: " + "  ".join(row))
    rms = (sum(e * e for e in errs) / len(errs)) ** 0.5
    print(f"\npredicted landing error: rms {rms:.2f} tones, max {max(abs(e) for e in errs):.2f} tones "
          f"({len(errs)} transitions; frame quantization + rail saturation)")
    # How each gray start state is made from a rail, for the validation runs.
    make = {}
    for t in range(1, TONES - 1):
        for approach, rail in (("b", 0), ("w", TONES - 1)):
            d, k, pred = plan(m, tl, (rail, None), t)
            make[f"{t}{approach}"] = {"rail": "white" if rail == 0 else "black", "dir": d, "frames": k, "pred": pred}
    lib = {"tones": tl, "step": step, "dead_time": {f"{a}{d}": v for (a, d), v in DT.items()},
           "full": FULL, "curves": {"b": m["b"], "w": m["w"]}, "table": table, "make": make}
    with open(OUT, "w") as f:
        json.dump(lib, f, indent=1)
    print(f"-> {os.path.normpath(OUT)}")


def runs(path):
    lib = json.load(open(path))
    for key, mk in [("0r", None), ("7r", None)] + [(k, v) for k, v in sorted(lib["make"].items())]:
        t = int(key[0])
        setup = "white b 0" if key == "0r" else "black w 0" if key == "7r" else f"{mk['rail']} {mk['dir']} {mk['frames']}"
        items = []
        targets = [u for u in range(8) if u != t]
        for rep in range(2):
            for u in (targets if rep == 0 else targets[::-1]):
                tr = lib["table"][f"{key}>{u}"]
                items.append(f"{tr['dir']} {tr['frames']} {u}")
        items += [f"- 0 {t}"] * (20 - len(items))
        print(f"{key} {setup} | " + " , ".join(items))


def check(lib_path, path):
    """Measured landings of gray_validate.sh against the targets and the predictions."""
    lib = json.load(open(lib_path))
    tl, step = lib["tones"], lib["step"]
    allt, allm, starts_err, worst = [], [], [], []
    print("start   made at (tone err)   transitions: landing error vs target in tones (model miss)")
    for line in open(path):
        key, s1, s2, tg = (part.split() for part in line.split("|"))
        key = key[0]
        t = int(key[0])
        start = [float(v) for v in s1]
        end = [float(v) for v in s2]
        targets = [int(v) for v in tg]
        holds = [e for e, u in zip(end, targets) if u == t]
        l0 = st.mean(start)
        se = (l0 - tl[t]) / step
        starts_err.append(se)
        errs = []
        for e, u in zip(end, targets):
            if u == t:
                continue
            tr = lib["table"][f"{key}>{u}"]
            et, em = (e - tl[u]) / step, (e - tr["pred"]) / step
            errs.append((u, et, em))
            allt.append(et)
            allm.append(em)
            worst.append((abs(et), f"{key}>{u}", et))
        byu = {}
        for u, et, em in errs:
            byu.setdefault(u, []).append((et, em))
        cells = "  ".join(f"{u}:{st.mean(v[0] for v in vs):+.2f}({st.mean(v[1] for v in vs):+.2f})" for u, vs in sorted(byu.items()))
        drift = (st.mean(holds) - l0) / step if holds else 0.0
        print(f"{key:4s}  {l0:.3f} ({se:+.2f})  hold drift {drift:+.2f}   {cells}")
    rms = lambda v: (sum(x * x for x in v) / len(v)) ** 0.5        # noqa: E731
    print(f"\nstart grays: rms {rms(starts_err):.2f} tones from their tone")
    print(f"transitions: rms {rms(allt):.2f} tones from target (model miss alone {rms(allm):.2f}); "
          f"max {max(abs(v) for v in allt):.2f}; within 0.5 tone: {sum(abs(v) <= 0.5 for v in allt)}/{len(allt)}")
    print("worst:", ", ".join(f"{k} {e:+.2f}" for _, k, e in sorted(worst, reverse=True)[:6]))


def refine(lib_path, path, limit=0.4):
    """One correction round from a validation run: where a measured landing
    missed its target by more than `limit` tones, shift that push by the miss
    over the model's slope (frames), likewise for the pushes making each start
    gray. Writes the library back; `measured` keeps the evidence."""
    lib = json.load(open(lib_path))
    m = {"b": lib["curves"]["b"], "w": lib["curves"]["w"]}
    tl, step = lib["tones"], lib["step"]
    changed = []

    def shift(entry, level_from, approach, miss, label):
        d, k = entry["dir"], entry["frames"]
        sign = 1 if d == "b" else -1
        slope = sign * (land(m, level_from, approach, d, k + 0.5) - land(m, level_from, approach, d, k - 0.5))
        if slope <= 0.01:
            return
        dk = -round(sign * miss * step / slope)
        nk = max(1, min(MAX_K, k + dk))
        if nk != k:
            entry["measured_miss_tones"] = round(miss, 2)
            entry["frames"] = nk
            changed.append(f"{label} {d}{k}->{d}{nk} ({miss:+.2f})")

    for line in open(path):
        key, s1, s2, tg = (part.split() for part in line.split("|"))
        key = key[0]
        t = int(key[0])
        start = [float(v) for v in s1]
        end = [float(v) for v in s2]
        targets = [int(v) for v in tg]
        l0 = st.mean(start)
        if key in lib["make"]:
            mk = lib["make"][key]
            rail = 0 if mk["rail"] == "white" else TONES - 1
            shift(mk, tl[rail], None, (l0 - tl[t]) / step, f"make {key}")
        for u in sorted(set(targets) - {t}):
            if u in (0, TONES - 1):
                continue                          # full pushes: saturate, nothing to tune
            miss = st.mean((e - tl[u]) / step for e, v in zip(end, targets) if v == u)
            if abs(miss) > limit:
                approach = None if key[1] == "r" else key[1]
                shift(lib["table"][f"{key}>{u}"], l0, approach, miss, f"{key}>{u}")
    json.dump(lib, open(lib_path, "w"), indent=1)
    print(f"{len(changed)} changes:\n  " + "\n  ".join(changed))


def rust(lib_path, out_path):
    """core/src/gray_data.rs from the library: frames per transition, curves, dead times."""
    lib = json.load(open(lib_path))
    tl = lib["tones"]
    white, black = tl[0], tl[-1]
    span = black - white

    def prog(levels, toward_black):
        vals = [(v - white) / span if toward_black else (black - v) / span for v in levels]
        out, hi = [], 0
        for v in vals:
            hi = max(hi, min(255, max(0, round(v * 255))))
            out.append(hi)
        return out

    frames = []
    for t in range(TONES):
        per_a = []
        for a in ("w", "b"):
            key = "0r" if t == 0 else "7r" if t == TONES - 1 else f"{t}{a}"
            per_a.append([0 if u == t else lib["table"][f"{key}>{u}"]["frames"] for u in range(TONES)])
        frames.append(per_a)
    dt = {k: round(v * 8) for k, v in lib["dead_time"].items()}
    cb, cw = prog(lib["curves"]["b"], True), prog(lib["curves"]["w"], False)
    fmt = lambda v: ", ".join(str(x) for x in v)          # noqa: E731
    lines = [
        "//! Gray library data, generated by `probe/gray_lib.py rust` from",
        "//! docs/phase5/gray-lib.json (camera-measured, 136 Hz; Phase 5 steps 1-2). Don't edit.",
        "",
        "/// Frames of push from settled tone t, approached from white (0) or black (1),",
        "/// to tone u: [t][approach][u] (0 on the diagonal). Rails get full pushes.",
        f"pub const FRAMES: [[[u8; {TONES}]; 2]; {TONES}] = [",
    ]
    for per_a in frames:
        lines.append("    [" + ", ".join(f"[{fmt(r)}]" for r in per_a) + "],")
    lines += [
        "];",
        "",
        "/// Progress toward black (from white) and toward white (from black), 0..=255,",
        f"/// after k = 0..={len(cb) - 1} frames of push from rest at the rail.",
        f"pub const TOWARD_BLACK: [u8; {len(cb)}] = [{fmt(cb)}];",
        f"pub const TOWARD_WHITE: [u8; {len(cw)}] = [{fmt(cw)}];",
        "",
        "/// Restart dead time from rest, 1/8 frames: [approach][push direction],",
        "/// approach and direction 0 = toward white, 1 = toward black.",
        f"pub const DEAD_TIME: [[u32; 2]; 2] = [[{dt['ww']}, {dt['wb']}], [{dt['bw']}, {dt['bb']}]];",
        "",
        f"/// Full pushes to the rails: [toward white, toward black].",
        f"pub const FULL: [u8; 2] = [{lib['full']['w']}, {lib['full']['b']}];",
        "",
    ]
    open(out_path, "w").write("\n".join(lines))
    print(f"-> {out_path}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "design":
        design(sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "runs":
        runs(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "rust":
        rust(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 4 and sys.argv[1] == "refine":
        refine(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 4 and sys.argv[1] == "check":
        check(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
