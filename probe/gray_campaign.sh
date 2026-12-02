#!/bin/bash
# Phase 5 gray response campaign (host side). See gray_ladder.py.
#   S=<scratch dir> probe/gray_campaign.sh TAG
# Needs: the inkdrv plugin off (inkdrv unloaded here, reloaded at the end), the
# camera stream on /dev/video3 (kindle-cam -z 1.5), trailrun.sh in /var/tmp.
# Results: $S/gray/TAG/results.txt, one line per run:
#   START A DIR | 20 start levels | 20 end levels      (levels: 0 white .. 1 black)
set -u
: "${S:?}"; TAG=${1:-pass1}
I=$(cd "$(dirname "$0")/.." && pwd); D=$S/gray; O=$D/$TAG; mkdir -p "$O"
K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"; export BK3_ROTATE=null
G="python3 -I $I/probe/gray_ladder.py"
grab() { sleep 1.5; python3 -I "$I/../kdc/cal-bk3/bk3cam.py" grab "$O/$1.png" 6 >/dev/null; }
session() { $G cmds "$D" "$@" | $K 'cat /var/tmp/gray.wrf > /sys/kernel/debug/inkprobe/wfm && NOCHECK=1 sh /var/tmp/session_np.sh' | grep -E "underrun|error|timeout|failed" ; }
[ -f "$D/gray.wrf" ] || $G build "$D"
$K 'cat > /var/tmp/gray.wrf' < "$D/gray.wrf"; $K 'cat > /var/tmp/gray_page.fb' < "$D/page.fb"
$K 'sed -e "s/^pid=.*/pid=/" -e "s|\$(dirname \"\$0\")|/mnt/us/inkdrv|" /mnt/us/inkdrv/session.sh > /var/tmp/session_np.sh'
$K 'cat /proc/kmsg' > "$O/kmsg.log" 2>&1 & KM=$!
# Register the camera on the clean marker page first; a refused registration
# (a cable or bezel edge taken for a marker) stops here, or BK3_H=<file> reuses one.
$K 'rm -f /var/tmp/trail.watchdog; HOLD=1800 sh /var/tmp/trailrun.sh begin >/dev/null' || exit 1
if [ -z "${BK3_H:-}" ]; then
	grab reg
	if ! (cd "$I" && python3 -I probe/ladder.py saveh "$O/reg.png" "$O/h.json"); then
		$K 'sh /var/tmp/trailrun.sh end >/dev/null'; kill $KM; exit 1
	fi
	export BK3_H=$O/h.json
fi
$K 'rmmod inkdrv; insmod /mnt/us/inkdrv/inkprobe.ko && echo "probe loaded"' || exit 1
: > "$O/results.txt"
run() {   # START A DIR
	local start=$1 a=$2 dir=$3 n="$1-$2-$3"
	$K 'cat /var/tmp/gray_page.fb > /dev/fb0; /mnt/us/koreader/fbink -q -s -f -W GC16 -w'
	[ "$start" = black ] && session black
	[ "$a" -gt 0 ] && session set "$start" "$a"
	grab "$n-1"
	session test "$dir"
	grab "$n-2"
	echo "$start $a $dir | $($G read "$O/$n-1.png" 2>/dev/null) | $($G read "$O/$n-2.png" 2>/dev/null)" | tee -a "$O/results.txt" | cut -c1-60
}
if [ -n "${ONLY:-}" ]; then
	run $ONLY       # one run, e.g. ONLY="white 4 b"
else
	run white 0 b; run black 0 w
	for a in 2 3 4 5 6 7 8 10; do
		for dir in b w; do run white $a $dir; run black $a $dir; done
	done
fi
$K 'rmmod inkprobe; insmod /mnt/us/inkdrv/inkdrv.ko && echo "inkdrv back"; sh /var/tmp/trailrun.sh end | uniq -c'
kill $KM; grep -i -E "underrun|oops|bug:" "$O/kmsg.log" | head -3
echo "$(wc -l < "$O/results.txt") runs -> $O/results.txt"
