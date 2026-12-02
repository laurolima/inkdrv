#!/bin/sh
# Runs inkprobe commands (stdin, one per line) with KOReader paused and the
# EPDC always handed back, then prints the probe log. On the Kindle.
set -u
D=/sys/kernel/debug/inkprobe
pid=$(pgrep -f reader.lua | head -1)
gate=$(cat /sys/module/epdc_pipe2/parameters/gate 2>/dev/null || echo N)
[ "$gate" = "N" ] || [ "$gate" = "0" ] || { echo "a kdc session is open (pipe2 gate $gate)"; exit 1; }
lsmod | grep -q '^inkprobe' || insmod "$(dirname "$0")/inkprobe.ko" || exit 1
[ -n "$pid" ] && kill -STOP "$pid"
finish() { echo release > $D/cmd 2>/dev/null; [ -n "$pid" ] && kill -CONT "$pid"; }
trap finish EXIT INT TERM
echo clear > $D/cmd
while read -r line; do
	[ -n "$line" ] && { echo "$line" > $D/cmd || echo "(failed: $line)"; }
done
finish; trap - EXIT
cat $D/cmd
# Handback check: a stock DU refresh of an unchanged corner must complete.
# NOCHECK=1 skips it (it redraws the top-left corner, e.g. a camera marker).
[ "${NOCHECK:-0}" = 1 ] && exit 0
if timeout 5 /mnt/us/koreader/fbink -q -s top=0,left=0,width=64,height=64 -W DU -w; then
	echo "stock check: ok"
else
	echo "stock check: FAILED"; dmesg | tail -3
fi
