#!/bin/sh
# One Phase 2 ladder on the Kindle (host side).
# usage: ladder_run.sh NAME PIXCLK_HZ|stock OUTDIR   (OUTDIR holds ladder.{wrf,cmds,fb})
# The stock driver draws ladder.fb (markers, reference strips) with GC16, we
# photograph, drive the ladder at PIXCLK_HZ, photograph again.
set -eu
name=$1 hz=$2 out=$3
K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"
cam=$(dirname "$0")/../../kdc/cal-bk3/bk3cam.py
$K 'cat > /var/tmp/ladder.fb && cat /var/tmp/ladder.fb > /dev/fb0 && timeout 5 /mnt/us/koreader/fbink -q -s -f -W GC16 -w' < "$out/ladder.fb"
$K 'cat > /var/tmp/ladder.wrf && cat /var/tmp/ladder.wrf > /sys/kernel/debug/inkprobe/wfm' < "$out/ladder.wrf"
python3 -I "$cam" grab "$out/$name-before.png" 6 >/dev/null
{ cat "$out/ladder.cmds"; [ "$hz" != stock ] && echo "clk $hz"; echo "start 5 0 0 0 800 600"; echo "frames 8"; echo "wait 3000"; } |
	$K 'NOCHECK=1 /mnt/us/inkdrv/session.sh' | grep -E "clk|frames|wait|error|restored|released"
python3 -I "$cam" grab "$out/$name-after.png" 6 >/dev/null
$K 'timeout 5 /mnt/us/koreader/fbink -q -s top=0,left=0,width=64,height=64 -W DU -w && echo "stock check: ok"'
