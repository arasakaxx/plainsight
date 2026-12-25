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
# Ports: TCP and UDP, one on loopback only, one in a network namespace of its own.
nc -l -p 5001 >/dev/null </dev/zero &
nc -l -s 127.0.0.1 -p 5002 >/dev/null </dev/zero &
nc -u -l -p 5003 >/dev/null </dev/zero &
unshare -n nc -l -p 5004 >/dev/null </dev/zero &
sleep 1
echo READY
while :; do sleep 100000; done
