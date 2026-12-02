#!/bin/sh
# Builds dist/inkdrv.koplugin from inkdrv.koplugin/ and ../kmod/inkdrv.ko
# (build the module first: ../kmod/build.sh). Install with install.sh.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$HERE/dist/inkdrv.koplugin
KO=$HERE/../kmod/inkdrv.ko
[ -f "$KO" ] || { echo "build.sh: no $KO; run kmod/build.sh" >&2; exit 1; }
rm -rf "$OUT"
mkdir -p "$OUT/bin"
cp "$HERE"/inkdrv.koplugin/*.lua "$HERE"/inkdrv.koplugin/inkdrv.sh "$OUT/"
cp "$HERE/SUPPORTED" "$HERE/../VERSION" "$OUT/"
# Which source this is: commit, -dirty if uncommitted changes went in.
rev=$(git -C "$HERE/.." rev-parse --short HEAD 2>/dev/null || echo unknown)
[ -z "$(git -C "$HERE/.." status --porcelain 2>/dev/null)" ] || rev=$rev-dirty
echo "$(cat "$HERE/../VERSION") $rev $(date -u +%Y-%m-%d)" > "$OUT/BUILD"
cp "$HERE/INSTALL.md" "$OUT/README.md"
cp "$KO" "$OUT/bin/"
chmod +x "$OUT/inkdrv.sh"
(cd "$OUT" && find . -type f ! -name MD5SUMS | sort | xargs md5sum > MD5SUMS)
echo "-> $OUT"
