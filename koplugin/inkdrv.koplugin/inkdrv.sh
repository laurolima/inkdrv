#!/bin/sh
# Device side of the inkdrv KOReader plugin (Kindle Basic 3, FW 5.16.21).
#
#   inkdrv.sh setup    load bin/inkdrv.ko, replacing an unused module of another build
#   inkdrv.sh status
#
# Nothing persists: a reboot unloads the module. A loaded module built for
# another ABI is found by the plugin (its ioctls fail with ENOTTY) and reported.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
say() { echo "inkdrv $(date '+%F %T'): $*"; }
[ "$(id -u)" = 0 ] || { say "must run as root"; exit 1; }
case "${1:-}" in
setup)
	# A loaded module from another build (or loaded by hand) is replaced when
	# nothing uses it: unticking and ticking the box picks up a new build.
	want=$(md5sum "$HERE/bin/inkdrv.ko" | cut -d' ' -f1)
	if grep -q '^inkdrv ' /proc/modules; then
		have=$(cat /var/tmp/inkdrv.loaded 2>/dev/null || echo unknown)
		if [ "$have" = "$want" ]; then
			say "module already loaded"
		elif rmmod inkdrv 2>/dev/null; then
			say "unloaded the module of another build ($have)"
		else
			say "a module of another build ($have) is loaded and in use; keeping it"
		fi
	fi
	if ! grep -q '^inkdrv ' /proc/modules; then
		# The driver needs 1 MB of contiguous memory; after long uptime it is
		# fragmented. Free caches and compact first, and retry once.
		for try in 1 2; do
			sync; echo 3 > /proc/sys/vm/drop_caches; echo 1 > /proc/sys/vm/compact_memory 2>/dev/null
			insmod "$HERE/bin/inkdrv.ko" && break
			say "insmod failed (try $try); compacting memory again"
			sleep 1
		done
		grep -q '^inkdrv ' /proc/modules && echo "$want" > /var/tmp/inkdrv.loaded &&
			say "module loaded: $(dmesg | grep 'inkdrv: abi' | tail -1)"
	fi
	[ -c /dev/inkdrv ] || { say "no /dev/inkdrv"; exit 1; } ;;
status)
	grep '^inkdrv ' /proc/modules || echo "inkdrv not loaded"
	for p in /sys/module/inkdrv/parameters/*; do [ -f "$p" ] && echo "${p##*/} $(cat "$p")"; done ;;
*)
	echo "usage: $0 setup | status" >&2; exit 2 ;;
esac
