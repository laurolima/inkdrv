#!/bin/sh
# Builds inkdrv.ko: the Rust core as one relocatable object, then Kbuild.
# Needs: KBUILD (prepared kernel tree, see prepare_kbuild.sh) and
# KINDLE_TC (koxtoolchain kindlehf bin directory), and KSRC (Amazon's
# linux-4.1.15 source, the one KBUILD was prepared from).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ws=$here/..
src=${KSRC:?set KSRC to the Amazon linux-4.1.15 source, see README}
: "${KBUILD:?set KBUILD (prepare_kbuild.sh)}" "${KINDLE_TC:?set KINDLE_TC to the kindlehf toolchain bin directory}"
cross=$KINDLE_TC/arm-kindlehf-linux-gnueabihf-
target=armv7a-none-eabi
lib=$ws/target/$target/release/libinkrs.a
rm -f "$here/inkdrv.ko" "$here/ink_rs.o_shipped"  # never ship a stale binary

[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
(cd "$ws" && cargo build -q -p inkrs --release --target $target)

# Pull in only what the ink_rs_* API needs, then make everything else local.
api=$("${cross}nm" -g --defined-only "$lib" | awk '$3 ~ /^ink_rs_/ {print $3}' | sort -u)
[ -n "$api" ] || { echo "no ink_rs_ symbols in $lib" >&2; exit 1; }
undef=$(printf ' -u %s' $api)
# shellcheck disable=SC2086
"${cross}ld" -r --gc-sections $undef -o "$here/ink_rs.full.o" "$lib"
printf '%s\n' $api > "$here/ink_rs.api"
# Drop LTO bitcode, mark the stack non-executable, and drop the build
# attributes: Rust's bare-metal target says "short enums", the kernel uses
# 32-bit ones. That is harmless because the C API passes no enums, only
# fixed-width integers (rule for every ink_rs_* signature).
"${cross}objcopy" --keep-global-symbols="$here/ink_rs.api" --strip-debug \
	--remove-section=.llvmbc --remove-section=.llvmcmd --remove-section=.ARM.attributes \
	--set-section-flags .note.GNU-stack=contents,readonly \
	"$here/ink_rs.full.o" "$here/ink_rs.o_shipped"
rm -f "$here/ink_rs.full.o"

make -s -C "$src" O="$KBUILD" ARCH=arm CROSS_COMPILE="$cross" \
	HOSTCFLAGS=-fcommon M="$here" modules
# Debug info carries the build machine's paths; the module ships without it.
"${cross}strip" --strip-debug "$here/inkdrv.ko"
if "${cross}strings" -n 6 "$here/inkdrv.ko" | grep -E "$HOME|$ws|$src|$KBUILD|/home/" >&2; then
	echo "build paths left in inkdrv.ko (above)" >&2; rm -f "$here/inkdrv.ko"; exit 1
fi
"$here/check_ko.sh" "$here/inkdrv.ko"
