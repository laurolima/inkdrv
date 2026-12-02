#!/bin/sh
# CPU share of inkdrv during a 10 s demo: the kernel thread, the client, and the whole CPU.
cd /mnt/us/inkdrv
k=$(pgrep -x inkdrv | head -1)
jiffies() { awk '{print $14 + $15}' /proc/$1/stat; }
busy() { awk '/^cpu / {print $2 + $3 + $4 + $7 + $8, $2 + $3 + $4 + $5 + $6 + $7 + $8}' /proc/stat; }
k0=$(jiffies $k); set -- $(busy); b0=$1 t0=$2
./inkctl demo 10 > /var/tmp/demo.out 2>&1 & d=$!
sleep 1; dpid=$(pgrep -f "inkctl demo" | tail -1); d0=$(jiffies $dpid)
wait $d
k1=$(jiffies $k); set -- $(busy); b1=$1 t1=$2
echo "inkdrv thread: $((k1 - k0)) jiffies; whole CPU busy: $(( 100 * (b1 - b0) / (t1 - t0) ))% over $(( t1 - t0 )) jiffies"
grep -E "frames|tick avg" /var/tmp/demo.out
