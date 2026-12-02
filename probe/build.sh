#!/bin/sh
# Builds inkprobe.ko (C only). Needs KBUILD and KINDLE_TC like kmod/build.sh.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cross=$KINDLE_TC/arm-kindlehf-linux-gnueabihf-
rm -f "$here/inkprobe.ko"  # never ship a stale binary after a failed build
make -s -C "$here/../../amazon-src/linux-4.1.15" O="$KBUILD" ARCH=arm CROSS_COMPILE="$cross" \
	HOSTCFLAGS=-fcommon M="$here" modules
"$here/../kmod/check_ko.sh" "$here/inkprobe.ko"
