#!/bin/sh
# Repeats suspend_test.sh; one summary line per cycle in suspend_loop.log.
L=/mnt/us/inkdrv/suspend_loop.log
: > $L
for i in 1 2 3 4 5 6 7 8 9; do
	/mnt/us/inkdrv/suspend_test.sh
	echo "cycle $i: $(grep -c "PM: suspend exit" /mnt/us/inkdrv/suspend.log) suspend, $(grep -o "stock check: [a-zA-Z]*" /mnt/us/inkdrv/suspend.log), $(grep -o "(active [0-9]*)" /mnt/us/inkdrv/suspend.log), $(grep -o "underruns [0-9]*" /mnt/us/inkdrv/suspend.log)" >> $L
	sync
	sleep 3
done
echo done >> $L
