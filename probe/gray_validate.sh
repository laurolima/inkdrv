#!/bin/bash
# Phase 5 step 2: check the gray library's transitions on the panel.
#   S=<scratch dir> BK3_H=<registration> probe/gray_validate.sh TAG
# One run per start state (gray_lib.py runs): stock GC16 page; [black]; the
# library's push from a rail makes the start gray; photo 1; each patch gets one
# library transition (each target twice; the rest hold); photo 2.
# Results: $S/gray/TAG/validate.txt: KEY | 20 start levels | 20 end levels | 20 target tones
set -u
: "${S:?}" "${BK3_H:?set BK3_H to a checked registration (docs/phase5/camera-h.json if the rig has not moved)}"
TAG=${1:-val1}; I=$(cd "$(dirname "$0")/.." && pwd); D=$S/gray; O=$D/$TAG; mkdir -p "$O"
K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"; export BK3_ROTATE=null BK3_H
G="python3 -I $I/probe/gray_ladder.py"
grab() { sleep 1.5; python3 -I "$I/../kdc/cal-bk3/bk3cam.py" grab "$O/$1.png" 6 >/dev/null </dev/null; }
session() { $G cmds "$D" "$@" | $K 'cat /var/tmp/gray.wrf > /sys/kernel/debug/inkprobe/wfm && NOCHECK=1 sh /var/tmp/session_np.sh' | grep -E "underrun|error|timeout|failed" ; }
$G build "$D" >/dev/null
$K 'cat > /var/tmp/gray.wrf' < "$D/gray.wrf"; $K 'cat > /var/tmp/gray_page.fb' < "$D/page.fb"
$K 'sed -e "s/^pid=.*/pid=/" -e "s|\$(dirname \"\$0\")|/mnt/us/inkdrv|" /mnt/us/inkdrv/session.sh > /var/tmp/session_np.sh'
$K 'cat /proc/kmsg' > "$O/kmsg.log" 2>&1 & KM=$!
$K 'rm -f /var/tmp/trail.watchdog; HOLD=900 sh /var/tmp/trailrun.sh begin >/dev/null; rmmod inkdrv; insmod /mnt/us/inkdrv/inkprobe.ko && echo "probe loaded"' || exit 1
: > "$O/validate.txt"
# The run list comes on fd 3: ffmpeg (in grab) and ssh read stdin.
while IFS='|' read -r head items <&3; do
	set -- $head; key=$1 rail=$2 dir=$3 k=$4
	pushes=$(echo "$items" | tr ',' '\n' | awk 'NF {print $1 ":" $2}' | tr '\n' ' ')
	targets=$(echo "$items" | tr ',' '\n' | awk 'NF {print $3}' | tr '\n' ' ')
	$K 'cat /var/tmp/gray_page.fb > /dev/fb0; /mnt/us/koreader/fbink -q -s -f -W GC16 -w' </dev/null
	[ "$rail" = black ] && session black </dev/null
	[ "$k" -gt 0 ] && session set "$rail" "$k" </dev/null
	grab "$key-1"
	session items $pushes </dev/null
	grab "$key-2"
	echo "$key | $($G read "$O/$key-1.png" 2>/dev/null) | $($G read "$O/$key-2.png" 2>/dev/null) | $targets" | tee -a "$O/validate.txt" | cut -c1-50
done 3< <(python3 -I "$I/probe/gray_lib.py" runs "$I/docs/phase5/gray-lib.json")
$K 'rmmod inkprobe; insmod /mnt/us/inkdrv/inkdrv.ko && echo "inkdrv back"; sh /var/tmp/trailrun.sh end | uniq -c'
kill $KM; grep -i -E "underrun|oops|bug:" "$O/kmsg.log" | head -3
echo "$(wc -l < "$O/validate.txt") runs -> $O/validate.txt"
