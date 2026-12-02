#!/bin/sh
# Builds a user release: runs the tests, builds the module and the plugin,
# and packs dist/inkdrv-<VERSION>.zip (unzip at the Kindle's root: it holds
# koreader/plugins/inkdrv.koplugin/) with dist/SHA256SUMS.
#
#   KSRC=<kernel source> KBUILD=<kernel build dir> KINDLE_TC=<toolchain bin> ./release.sh
#
# Same environment as kmod/build.sh (see README, "Build").
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
: "${KSRC:?set KSRC (see README)}" "${KBUILD:?set KBUILD (kmod/prepare_kbuild.sh)}" "${KINDLE_TC:?set KINDLE_TC to the kindlehf toolchain bin folder}"
V=$(cat VERSION)
[ -z "$(git status --porcelain 2>/dev/null)" ] || echo "release.sh: warning: uncommitted changes (the build is marked -dirty)"

[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
cargo test -q --release -p inkcore -p inksim
kmod/build.sh
sh koplugin/build.sh

ZIP=dist/inkdrv-$V.zip
mkdir -p dist
rm -f "$ZIP"
python3 -I - "$HERE/koplugin/dist/inkdrv.koplugin" "$ZIP" <<'PY'
import os, sys, zipfile
src, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for root, _, files in sorted(os.walk(src)):
        for f in sorted(files):
            path = os.path.join(root, f)
            z.write(path, os.path.join("koreader/plugins/inkdrv.koplugin", os.path.relpath(path, src)))
PY
(cd dist && sha256sum "inkdrv-$V.zip" > SHA256SUMS)
echo "-> $ZIP ($(cat koplugin/dist/inkdrv.koplugin/BUILD))"
