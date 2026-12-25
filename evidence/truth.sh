#!/bin/sh
# What the machine itself says it runs: pid, parent, uid, state, threads and
# name of each process, and first the id of the shell that asks, whose own
# processes are not part of what is compared. Few programs are started, as on
# a slow host each takes long.
echo "asker $$ $(readlink /proc/self/ns/pid)"
cat /proc/[0-9]*/status 2>/dev/null | awk '
    function say() { if (p) print p, q, u, s, t, n; p = "" }
    /^Name:/ { say(); n = $0; sub(/^Name:[ \t]*/, "", n) } /^State:/ { s = $2 } /^Pid:/ { p = $2 }
    /^PPid:/ { q = $2 } /^Uid:/ { u = $2 } /^Threads:/ { t = $2 } END { say() }'
# Its sockets, of each network namespace some process is in: which namespace,
# then the kernel's own tables, then who has which open.
ls -l /proc/[0-9]*/ns/net 2>/dev/null | awk '/net:\[/ && !seen[$NF]++ { print $(NF-2), $NF }' | while read -r path n; do
    echo "netns $n"
    for t in tcp tcp6 udp udp6; do
        [ -r "${path%/ns/net}/net/$t" ] && awk -v t=$t 'FNR>1{print "sock", t, $2, $3, $4, $8, $10}' "${path%/ns/net}/net/$t"
    done
done
ls -l /proc/[0-9]*/fd 2>/dev/null | awk '/^\/proc\// { split($1, a, "/"); p = a[3] } / socket:/ { print "open", p, $NF }'
# Its modules.
while read -r name size used _ state _; do echo "module $name $size $used $state"; done </proc/modules
# Its command lines, all in one piece: they may hold any byte.
echo commands
head -c 4096 /proc/[0-9]*/cmdline 2>/dev/null | base64
