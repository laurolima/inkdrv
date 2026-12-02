#!/bin/sh
# Device side of the inkdrv KOReader plugin (Kindle Basic 3, FW 5.16.21).
#
#   inkdrv.sh check    is this Kindle what the module was built for (SUPPORTED)?
#   inkdrv.sh setup    check, then load bin/inkdrv.ko, replacing an unused module of another build
#   inkdrv.sh status
#
# Nothing persists: a reboot unloads the module. A loaded module built for
# another ABI is found by the plugin (its ioctls fail with ENOTTY) and reported.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
say() { echo "inkdrv $(date '+%F %T'): $*"; }
[ "$(id -u)" = 0 ] || { say "must run as root"; exit 1; }
# Refuses anything but the kernel build and SoC this module was made for
# (SUPPORTED, written by build.sh): insmod would fail cryptically, or worse.
supported() {
	S=$HERE/SUPPORTED
	[ -f "$S" ] || { say "no SUPPORTED file; reinstall the plugin"; return 1; }
	want_rel=$(sed -n 's/^kernel_release=//p' "$S")
	want_ver=$(sed -n 's/^kernel_version=//p' "$S")
	soc=$(sed -n 's/^soc=//p' "$S")
	firmware=$(sed -n 's/^firmware=//p' "$S")
	device=$(sed -n 's/^device=//p' "$S")
	if ! tr '\0' '\n' < /proc/device-tree/compatible 2>/dev/null | grep -qx "$soc"; then
		say "unsupported device: this build is for the $device"
		return 1
	fi
	if [ "$(uname -r)" != "$want_rel" ] || [ "$(uname -v)" != "$want_ver" ]; then
		say "unsupported firmware: this build is for firmware $firmware (kernel $want_rel $want_ver); this Kindle runs $(uname -r) $(uname -v)"
		return 1
	fi
}

case "${1:-}" in
check)
	supported && say "supported" ;;
setup)
	supported || exit 3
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
			say "insmod failed (try $try): $(dmesg | tail -1)"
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
	echo "usage: $0 check | setup | status" >&2; exit 2 ;;
esac
