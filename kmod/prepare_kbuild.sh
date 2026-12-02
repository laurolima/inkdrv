#!/bin/sh
# Prepares an out-of-tree kernel build directory for inkdrv.ko:
#  - Amazon's linux-4.1.15 configured with the device's own config,
#  - Module.symvers = CRCs harvested from the device's modules
#    (symvers/device.symvers, via symvers/harvest_crcs.py), plus CRCs that
#    genksyms computes in this tree for exports no device module uses.
# The computed CRCs are cross-checked against every harvested one first.
# Usage: KSRC=<Amazon linux-4.1.15> KBUILD=<dir> KINDLE_TC=<kindlehf bin dir> prepare_kbuild.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=${KSRC:?set KSRC to the Amazon linux-4.1.15 source, see README}
: "${KBUILD:?set KBUILD to a build directory}" "${KINDLE_TC:?set KINDLE_TC to the kindlehf toolchain bin directory}"
cross=$KINDLE_TC/arm-kindlehf-linux-gnueabihf-
mk() { make -s -C "$src" O="$KBUILD" ARCH=arm CROSS_COMPILE="$cross" HOSTCFLAGS=-fcommon "$@"; }

# Objects whose exports inkdrv (or the overlap check) needs.
objs="kernel/kallsyms.o mm/vmalloc.o kernel/time/hrtimer.o drivers/clk/clk.o
 drivers/base/bus.o drivers/base/core.o drivers/base/platform.o arch/arm/vfp/vfpmodule.o
 kernel/irq/manage.o kernel/irq/irqdesc.o arch/arm/kernel/armksyms.o arch/arm/mm/dma-mapping.o
 arch/arm/mm/ioremap.o kernel/power/main.o kernel/reboot.o drivers/char/misc.o kernel/kthread.o
 kernel/time/timer.o kernel/printk/printk.o kernel/module.o kernel/params.o mm/slab_common.o
 mm/slub.o kernel/locking/mutex.o kernel/locking/spinlock.o arch/arm/lib/delay.o
 fs/debugfs/inode.o fs/debugfs/file.o kernel/workqueue.o kernel/time/timekeeping.o
 mm/memory.o mm/util.o lib/dump_stack.o kernel/irq/chip.o kernel/notifier.o kernel/panic.o
 kernel/sched/wait.o kernel/sched/completion.o mm/mmap.o fs/read_write.o
 lib/div64.o lib/vsprintf.o lib/string.o fs/libfs.o"

mkdir -p "$KBUILD"
zcat "$here/config-4.1.15-lab126.gz" > "$KBUILD/.config"
mk olddefconfig
mk -j"$(nproc)" modules_prepare
# shellcheck disable=SC2086
mk -j"$(nproc)" $objs

computed=$KBUILD/computed.crcs
(cd "$KBUILD" && "${cross}nm" $objs) | awk '$3 ~ /^__crc_/ {sub("__crc_", "", $3); print $1, $3}' | sort -u -k2 > "$computed"
python3 -I - "$here/symvers/device.symvers" "$computed" "$KBUILD/Module.symvers" <<'EOF'
import sys
dev_path, comp_path, out_path = sys.argv[1:]
dev = {l.split("\t")[1]: int(l.split("\t")[0], 16) for l in open(dev_path)}
comp = {l.split()[1]: int(l.split()[0][-8:], 16) for l in open(comp_path)}
both = dev.keys() & comp.keys()
bad = sorted(s for s in both if dev[s] != comp[s])
if bad or len(both) < 100:
    sys.exit(f"computed CRCs disagree with the device: {len(both)} shared, mismatches {bad[:10]}")
merged = {**comp, **dev}
with open(out_path, "w") as f:
    for s in sorted(merged):
        f.write(f"0x{merged[s]:08x}\t{s}\tvmlinux\tEXPORT_SYMBOL\n")
print(f"Module.symvers: {len(merged)} symbols ({len(both)} computed CRCs verified against the device)")
EOF
