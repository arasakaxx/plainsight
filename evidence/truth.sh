#!/bin/sh
# What the machine itself says it runs: name, state, pid, ppid and uid of each
# process, and first the id of the shell that asks, whose own processes are
# not part of what is compared.
echo "asker $$ $(readlink /proc/self/ns/pid)"
for s in /proc/[0-9]*/status; do
    awk '/^Name/{n=$0; sub(/^Name:[ \t]*/, "", n)} /^State/{s=$2} /^Pid/{p=$2} /^PPid/{q=$2} /^Uid/{u=$2} /^Threads/{t=$2}
         END{if (p) print p, q, u, s, t, n}' "$s" 2>/dev/null
done
# Its sockets, of each network namespace some process is in: which namespace,
# then the kernel's own tables, then who has which open.
seen=
for p in /proc/[0-9]*; do
    n=$(readlink "$p/ns/net" 2>/dev/null) || continue
    case "$seen" in *"$n"*) continue ;; esac
    seen="$seen $n"
    echo "netns $n"
    for t in tcp tcp6 udp udp6; do
        [ -r "$p/net/$t" ] && awk -v t=$t 'FNR>1{print "sock", t, $2, $3, $4, $8, $10}' "$p/net/$t"
    done
done
for f in /proc/[0-9]*/fd/*; do
    l=$(readlink "$f" 2>/dev/null) || continue
    case "$l" in socket:*) p=${f#/proc/}; echo "open ${p%%/*} $l" ;; esac
done
# Its modules.
while read -r name size used _ state _; do echo "module $name $size $used $state"; done 2>/dev/null </proc/modules
