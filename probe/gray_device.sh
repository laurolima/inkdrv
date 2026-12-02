#!/bin/bash
# Phase 5 step 3: gray mode through the real driver, measured with the camera.
#   S=<scratch dir> BK3_H=<registration> probe/gray_device.sh TAG
# Stock GC16 of the gray ladder page, then 6 steps: patch k shows tone
# seq[s] (t0 = (k-1) % 8; t0, +3, +6, +1, +5, +0), drawn by INKCTL_GRAY=1
# inkctl show (acquire, submit, release each step: the CP hand-off too); photo.
# Results: $S/gray/TAG/device.txt: STEP | 20 levels | 20 tones
set -u
: "${S:?}" "${BK3_H:?}"
TAG=${1:-dev1}; I=$(cd "$(dirname "$0")/.." && pwd); D=$S/gray; O=$D/$TAG; mkdir -p "$O"
K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"; export BK3_ROTATE=null BK3_H
G="python3 -I $I/probe/gray_ladder.py"
$G build "$D" >/dev/null
python3 -I - "$D/page.fb" "$O" <<'PY'
import sys, os
sys.path.insert(0, os.path.join(os.environ["I"] if "I" in os.environ else ".", "probe"))
PY
python3 -I -c "
import sys; sys.path.insert(0, '$I/probe'); import ladder
page = open('$D/page.fb', 'rb').read()
gray = [255, 219, 182, 146, 109, 73, 36, 0]
steps = [0, 3, 6, 1, 5, 0]
for s, off in enumerate(steps):
    fb = bytearray(page); tones = []
    for k, x, y in ladder.patches():
        t = ((k - 1) % 8 + off) % 8; tones.append(t)
        for yy in range(y, y + ladder.PATCH):
            fb[yy * ladder.FB_STRIDE + x:yy * ladder.FB_STRIDE + x + ladder.PATCH] = bytes([gray[t]]) * ladder.PATCH
    open('$O/step%d.fb' % s, 'wb').write(fb); open('$O/step%d.tones' % s, 'w').write(' '.join(map(str, tones)))
"
for s in 0 1 2 3 4 5; do $K "cat > /var/tmp/gstep$s.fb" < "$O/step$s.fb"; done
$K 'cat > /var/tmp/gray_page.fb' < "$D/page.fb"
$K 'cat /proc/kmsg' > "$O/kmsg.log" 2>&1 & KM=$!
$K 'rm -f /var/tmp/trail.watchdog; HOLD=300 sh /var/tmp/trailrun.sh begin >/dev/null; cat /var/tmp/gray_page.fb > /dev/fb0; /mnt/us/koreader/fbink -q -s -f -W GC16 -w'
: > "$O/device.txt"
for s in 0 1 2 3 4 5; do
	$K "cat /var/tmp/gstep$s.fb > /dev/fb0; INKCTL_GRAY=1 /mnt/us/inkdrv/inkctl show | grep -E 'LUTs|hand-backs'" | sed 's/^/   /'
	sleep 1.5; python3 -I "$I/../kdc/cal-bk3/bk3cam.py" grab "$O/step$s.png" 6 >/dev/null </dev/null
	echo "$s | $($G read "$O/step$s.png" 2>/dev/null) | $(cat "$O/step$s.tones")" >> "$O/device.txt"
done
$K 'sh /var/tmp/trailrun.sh end | uniq -c'
kill $KM; grep -i -E "underrun|oops|bug:" "$O/kmsg.log" | head -3
python3 -I - "$O/device.txt" "$I/docs/phase5/gray-lib.json" <<'PY'
import json, sys, statistics as st
lib = json.load(open(sys.argv[2])); tl, step = lib["tones"], lib["step"]
allerr = []
for line in open(sys.argv[1]):
    s, lv, tn = (p.split() for p in line.split("|"))
    errs = [(float(l) - tl[int(t)]) / step for l, t in zip(lv, tn)]
    allerr += errs
    rms = (sum(e * e for e in errs) / len(errs)) ** 0.5
    print(f"step {s[0]}: rms {rms:.2f} tones, max {max(abs(e) for e in errs):.2f}, mean {st.mean(errs):+.2f}  "
          + " ".join(f"{e:+.1f}" for e in errs))
rms = (sum(e * e for e in allerr) / len(allerr)) ** 0.5
print(f"all {len(allerr)}: rms {rms:.2f} tones, within 0.5 tone {sum(abs(e) <= 0.5 for e in allerr)}/{len(allerr)}")
PY
