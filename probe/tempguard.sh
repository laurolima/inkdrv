#!/bin/sh
# Temperature-guard checks on the Kindle (inkdrv loaded, KOReader paused).
set -u
D=/mnt/us/inkdrv; P=/sys/module/inkdrv/parameters
stock() { timeout 5 /mnt/us/koreader/fbink -q -s top=0,left=0,width=64,height=64 -W DU -w && echo "   stock check: ok" || echo "   stock check: FAILED"; }
window() { echo $1 > $P/temp_min_c; echo $2 > $P/temp_max_c; }
echo "== 1. normal 3 s demo"
$D/inkctl demo 3 > /var/tmp/tg1.out 2>&1; echo "   rc $?"; grep -E "missed|panel" /var/tmp/tg1.out | sed 's/^/   /'
T=$(awk '/^panel/{print $2}' /var/tmp/tg1.out)
echo "== 2. window $((T-10))..$((T-5)) C (panel $T C): acquire must fail"
window $((T-10)) $((T-5))
$D/inkctl demo 2; echo "   rc $?"; dmesg | grep inkdrv | tail -1 | sed 's/^/   /'; stock
window 18 30
echo "== 3. window moves away 3 s into a 40 s demo: hand-back within ~10 s"
( $D/inkctl demo 40 > /var/tmp/tg3.out 2>&1; echo "rc $?" >> /var/tmp/tg3.out ) &
sleep 3; window $((T-10)) $((T-5)); t0=$(date +%s)
while ! grep -q "^rc" /var/tmp/tg3.out; do sleep 1; [ $(( $(date +%s) - t0 )) -gt 30 ] && break; done
echo "   demo ended $(( $(date +%s) - t0 )) s after the change"; sed 's/^/   /' /var/tmp/tg3.out
dmesg | grep inkdrv | tail -1 | sed 's/^/   /'; stock
window 18 30
echo "== 4. window back to 18..30: normal 2 s demo"
$D/inkctl demo 2 > /var/tmp/tg4.out 2>&1; echo "   rc $?"; grep -E "missed|panel" /var/tmp/tg4.out | sed 's/^/   /'
