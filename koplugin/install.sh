#!/bin/sh
# Installs or updates dist/inkdrv.koplugin on the Kindle, also while KOReader
# runs (it takes effect at KOReader's next start).
#
#   sh install.sh [root@HOST]        (default ${KINDLE_SSH:-root@kindle}, ssh port 2222)
#
# As kdc/koreader/install.sh: files are staged on the same FAT mount
# (fuse.fsp) and renamed into place; a file a process has open is never
# replaced (on fuse.fsp that pulls it from under the process); the installed
# files are backed up to /mnt/us/inkdrv/backup/; inkdrv.log stays; MD5SUMS
# is checked at the end.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
HOST=${1:-${KINDLE_SSH:-root@kindle}}
DIST=$HERE/dist/inkdrv.koplugin
[ -f "$DIST/MD5SUMS" ] || { echo "install.sh: build first (build.sh)" >&2; exit 1; }
tar -C "$DIST" -cf - . | ssh -p 2222 -o BatchMode=yes "$HOST" '
set -eu
P=/mnt/us/koreader/plugins/inkdrv.koplugin
ST=/mnt/us/koreader/plugins/.inkdrv-staging
rm -rf "$ST"; mkdir -p "$ST"; tar -xf - -C "$ST"
in_use() {
	grep -qsF "$1" /proc/[0-9]*/maps && return 0
	for d in /proc/[0-9]*/fd; do
		ls -l "$d" 2>/dev/null | grep -qF -- "-> $1" && return 0
	done
	return 1
}
if [ -d "$P" ]; then
	B=/mnt/us/inkdrv/backup/inkdrv.koplugin-$(date +%Y%m%d-%H%M%S)
	mkdir -p "$B"
	(cd "$P" && find . -type f ! -name inkdrv.log | while read -r f; do
		mkdir -p "$B/$(dirname "$f")"; cp -p "$f" "$B/$f"; done)
	echo "backup: $B"
fi
mkdir -p "$P"
(cd "$ST" && find . -type f) | while read -r f; do
	f=${f#./}
	mkdir -p "$P/$(dirname "$f")"
	if [ -f "$P/$f" ] && cmp -s "$ST/$f" "$P/$f"; then continue; fi
	if [ -f "$P/$f" ] && in_use "$P/$f"; then
		echo "install.sh: $f is in use by a running process; not replaced" >&2
		exit 1
	fi
	mv -f "$ST/$f" "$P/$f"
	echo "updated: $f"
done
rm -rf "$ST"
cd "$P" && md5sum -c MD5SUMS | grep -v ": OK\$" || echo "MD5SUMS: all files OK"
'
