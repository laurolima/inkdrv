#!/bin/sh
# bench.sh TAG: noise floor + 2 trail passes, KOReader paused throughout. Host side.
set -u
S=${S:?set S to a scratch dir holding trail-white.fb / trail-black.fb}
I=$(cd "$(dirname "$0")/.." && pwd)
K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"; T=$1; mkdir -p $S/$T
grab() { sleep 1; BK3_ROTATE=null python3 -I $I/../kdc/cal-bk3/bk3cam.py grab $S/$T/$1.png 6 >/dev/null; }
PAGE=${PAGE:-white}; INK=0; [ $PAGE = black ] && INK=255
$K 'cat > /var/tmp/trail.fb' < $S/trail-$PAGE.fb || exit 1
$K 'rm -f /var/tmp/trail.watchdog; HOLD=240 sh /var/tmp/trailrun.sh begin' || exit 1
grab cleanA; $K 'sh /var/tmp/trailrun.sh clean' >/dev/null; grab cleanB
for r in 1 2; do
  $K "sh /var/tmp/trailrun.sh demo $INK" | grep -E "frames|tick"; grab fast$r
  $K 'sh /var/tmp/trailrun.sh clean' >/dev/null; grab clean$r
done
$K 'sh /var/tmp/trailrun.sh end' | head -1
cd $I
echo "noise:";  python3 -I probe/trail.py read $S/$T/cleanA.png $S/$T/cleanB.png; python3 -I $I/probe/trail_signed.py $S/$T/cleanA.png $S/$T/cleanB.png 2>/dev/null
for r in 1 2; do echo "trail $r:"; python3 -I probe/trail.py read $S/$T/fast$r.png $S/$T/clean$r.png $S/$T/diff$r.png; python3 -I $I/probe/trail_signed.py $S/$T/fast$r.png $S/$T/clean$r.png 2>/dev/null; done
