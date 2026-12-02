#!/bin/sh
# trailrun.sh begin|demo|clean|end — KOReader paused between begin and end; watchdog resumes it after 180 s.
set -u
FBINK=/mnt/us/koreader/fbink
case "$1" in
begin)
  pids="$(pidof reader.lua) $(pidof cvm)"; echo "$pids" > /var/tmp/trail.pids
  kill -STOP $pids
  cat /dev/fb0 > /var/tmp/inkfb.raw
  tok=$$.$(date +%s); echo $tok > /var/tmp/trail.token
  nohup sh -c "sleep ${HOLD:-180}; [ \"\$(cat /var/tmp/trail.token 2>/dev/null)\" = $tok ] && sh /var/tmp/trailrun.sh end && echo watchdog > /var/tmp/trail.watchdog" </dev/null >/dev/null 2>&1 &
  cat /var/tmp/trail.fb > /dev/fb0 && $FBINK -q -s -f -W GC16 -w && echo "trail page up" ;;
demo) cd /mnt/us/inkdrv && ./inkctl demo 10 ${2:-0} > /var/tmp/demo.out 2>&1; echo "demo rc $?"; cat /var/tmp/demo.out ;;
clean) cat /var/tmp/trail.fb > /dev/fb0 && $FBINK -q -s -f -W GC16 -w && echo "clean GC16 done" ;;
end)
  cat /var/tmp/inkfb.raw > /dev/fb0; $FBINK -q -s -f -W GC16 -w
  [ -f /var/tmp/trail.pids ] && kill -CONT $(cat /var/tmp/trail.pids); rm -f /var/tmp/trail.pids /var/tmp/trail.token
  for p in $(pidof reader.lua); do grep State /proc/$p/status; done ;;
esac
