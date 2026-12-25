#!/bin/sh
# What the machine itself says it runs: name, state, pid, ppid and uid of each
# process, and first the id of the shell that asks, whose own processes are
# not part of what is compared.
echo "asker $$"
for s in /proc/[0-9]*/status; do
    awk '/^Name/{n=$0; sub(/^Name:[ \t]*/, "", n)} /^State/{s=$2} /^Pid/{p=$2} /^PPid/{q=$2} /^Uid/{u=$2} /^Threads/{t=$2}
         END{if (p) print p, q, u, s, t, n}' "$s" 2>/dev/null
done
