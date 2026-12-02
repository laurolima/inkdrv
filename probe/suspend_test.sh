#!/bin/sh
# Suspend while inkdrv is borrowed: the PM notifier must hand back first.
L=/mnt/us/inkdrv/suspend.log
cd /mnt/us/inkdrv
echo "start $(cat /proc/uptime)" > $L
./inkctl demo 30 >> $L 2>&1 & pid=$!
sleep 3
echo "suspending $(date)" >> $L; sync
rtcwake -d rtc1 -m mem -s 10 >> $L 2>&1
echo "resumed $(date) rc=$?" >> $L
sleep 2
kill $pid 2>/dev/null; wait $pid
./inkctl stats >> $L 2>&1
if timeout 5 /mnt/us/koreader/fbink -q -s top=0,left=0,width=64,height=64 -W DU -w; then echo "stock check: ok" >> $L; else echo "stock check: FAILED" >> $L; fi
dmesg | grep -E "inkdrv|epdc|PM:|Freezing|Restarting" | tail -15 >> $L
timeout 5 /mnt/us/koreader/fbink -q -s -f -W GC16 -w && echo restored >> $L
sync
