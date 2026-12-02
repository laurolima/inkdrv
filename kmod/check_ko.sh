#!/bin/sh
# Gate for every inkdrv.ko build: what the 4.1 ARM kernel will accept and
# what keeps Rust code safe in kernel context. Exits non-zero on any failure.
set -eu
ko=$1
cross=$KINDLE_TC/arm-kindlehf-linux-gnueabihf-
symvers=$KBUILD/Module.symvers
fail=0
bad() { echo "check_ko: $*" >&2; fail=1; }

# 1. Relocation types the 4.1 ARM module loader handles (arch/arm/kernel/module.c).
ok_rel='R_ARM_(NONE|ABS32|TARGET1|PC24|CALL|JUMP24|V4BX|PREL31|MOVW_ABS_NC|MOVT_ABS|THM_CALL|THM_JUMP24|THM_MOVW_ABS_NC|THM_MOVT_ABS)$'
rels=$("${cross}readelf" -rW "$ko" | awk '/^[0-9a-f]+ /{print $3}' | sort -u)
for r in $rels; do echo "$r" | grep -Eq "$ok_rel" || bad "unsupported relocation $r"; done

# 2. Every undefined symbol has a CRC the running kernel agrees with.
for s in $("${cross}nm" -u "$ko" | awk '{print $2}'); do
	grep -q "	$s	" "$symvers" || bad "no CRC for imported symbol $s"
done

# 3. No VFP/NEON instructions outside neon_* functions (they need kernel_neon_begin).
"${cross}objdump" -d "$ko" | awk '
	/^[0-9a-f]+ <.*>:$/ { fn = $2 }
	$3 ~ /^(v[a-z]|fld|fst|fmrx|fmxr)/ && fn !~ /neon_/ { print fn, $3; n++ }
	END { exit n > 0 }' >/dev/null || bad "VFP/NEON instruction outside neon_* functions"

# 4. Kernel stack: no frame larger than 512 bytes.
max=$("${cross}objdump" -d "$ko" | sed -n 's/.*sub[[:space:]]*sp, sp, #\([0-9]*\).*/\1/p' | sort -n | tail -1)
[ "${max:-0}" -le 512 ] || bad "stack frame of $max bytes"

# 5. Report software divides (the Cortex-A9 has no divide instruction); hot paths should have none.
divs=$("${cross}objdump" -dr "$ko" | grep -c 'R_ARM_CALL.*__aeabi_[iu]*l*divmod\|R_ARM_CALL.*__aeabi_[iu]div\|bl.*<__aeabi_[iu]*l*div' || true)
echo "check_ko: $divs software divide call sites"

# 6. No constructors or thread-local storage.
"${cross}readelf" -SW "$ko" | grep -Eq '\.(init_array|ctors|tdata|tbss)' && bad "constructors or TLS present"

# 7. Same vermagic and struct module size as the stock driver.
stock=$(dirname "$0")/../../driver/device/mxc_epdc_v2_fb.ko
vermagic() { "${cross}objcopy" -O binary --only-section=.modinfo "$1" /dev/stdout | tr '\0' '\n' | sed -n 's/^vermagic=//p'; }
modsize() { "${cross}readelf" -SW "$1" | awk '{for (i = 1; i < NF; i++) if ($i == ".gnu.linkonce.this_module") print $(i + 4)}'; }
[ "$(vermagic "$ko")" = "$(vermagic "$stock")" ] || bad "vermagic '$(vermagic "$ko")'"
[ "$(modsize "$ko")" = "$(modsize "$stock")" ] || bad "this_module size 0x$(modsize "$ko") vs stock 0x$(modsize "$stock")"

[ $fail -eq 0 ] && echo "check_ko: $ko OK (max frame ${max:-0} B, relocs: $(echo $rels | tr '\n' ' '))"
exit $fail
