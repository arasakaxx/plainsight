#!/bin/sh
# Runs inside a test machine: processes with known names, users, threads and
# states, for a listing to be compared with.
mkdir -p /tmp/s; cd /tmp/s
for n in sent-alpha sent-bravo sent-charlie; do
  printf '#!/bin/sh\nsleep 100000 &\nwait\n' >$n; chmod 755 $n
done
./sent-alpha &
su -s /bin/sh nobody -c /tmp/s/sent-bravo &
./sent-charlie & C=$!
sleep 1; kill -STOP $C
sh -c 'sleep 0 & exec sleep 100000' &   # leaves a zombie: the parent never waits
echo READY
while :; do sleep 100000; done
