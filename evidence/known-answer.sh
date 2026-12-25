#!/bin/bash
# Known answers: machines of several images, each with its real program and the
# sentinels, read ROUNDS times. Before each round one process and one port are
# made whose name and number only this test knows, and the last ones are ended.
# usage: known-answer.sh OUT-DIR ROUNDS NETWORK-ID
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); out=$1 rounds=$2 network=$3
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/result"
threads='import socket, threading, time
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind(("127.0.0.1", 5353)); u.connect(("127.0.0.1", 5354))
t = socket.socket(socket.AF_INET6); t.bind(("::1", 8000)); t.listen()
for n in range(12): threading.Thread(target=time.sleep, args=(1e6,)).start()'
images=(
    'docker.io/library/busybox:1.37|httpd -p 8080 -h /tmp'
    'docker.io/library/alpine:3.22|crond'
    'docker.io/library/nginx:1.29-alpine|nginx'
    'docker.io/library/redis:8-alpine|redis-server --port 6379 >/dev/null 2>&1 &'
    "docker.io/library/python:3.13-alpine|python3 -c '$threads' &"
)
for line in "${images[@]}"; do
    image=${line%%|*} program=${line#*|} name=$(basename "${line%%|*}" | tr ':.' '--')
    disk=$(vx disk from-image "$image" --name "known-$name" --json | jq -r '.id // empty')
    [ -n "$disk" ] && vx disk wait "$disk" >/dev/null 2>&1 || { echo "$image: NO DISK" | tee -a "$out/result"; continue; }
    machine=$(vx machine create "$disk" --name "known-$name" --memory 512M --net "eth0=$network" --command sh --json -- -c "$program
$(cat "$here/sentinel.sh")" | jq -r '.id // empty')
    [ -n "$machine" ] || { echo "$image: NO MACHINE" | tee -a "$out/result"; continue; }
    for _ in $(seq 120); do vx machine logs "$machine" 2>/dev/null | grep -q READY && break; sleep 2; done
    same=0 silent=0
    for n in $(seq "$rounds"); do
        at=$out/$name.$n; new="r$n-$RANDOM" port=$((20000 + RANDOM % 9999)); why=
        try() { for _ in 1 2 3 4; do vx machine exec "$machine" -- sh -c "$1" >"$2" 2>/dev/null && [ -s "$2" ] && return; silent=$((silent + 1)); done; why="the machine did not answer"; }
        # One made twice, because the first try was slow to answer, is no harm.
        try "cd /tmp/s; [ -e $new ] || { for p in \$(cat last 2>/dev/null); do kill -9 \$p; done
printf '#!/bin/sh\nsleep 100000 &\nwait\n' >$new; chmod 755 $new
setsid ./$new </dev/null >/dev/null 2>&1 & echo \$! >last; setsid nc -l -p $port </dev/zero >/dev/null 2>&1 & echo \$! >>last; sleep 1; }; echo made" "$at.made"
        try "$(cat "$here/truth.sh")" "$at.before"
        "$plainsight" ps "$machine" --json >"$at.json" 2>"$at.note"; code=$?
        try "$(cat "$here/truth.sh")" "$at.after"
        if [ -z "$why" ]; then
            [ "$code" = 0 ] || why="plainsight ended with $code: $(tail -1 "$at.note")"
            for side in before after; do python3 "$here/compare.py" "$at.json" "$at.$side" >"$at.$side.compared" 2>&1 || why="$why; DIFFERENT from the machine $side: $(grep DIFFERS "$at.$side.compared" | head -3 | tr '\n' ' ')"; done
            jq -e --arg n "$new" --argjson p "$port" 'any(.processes[]; .name == $n) and any(.sockets[]; .port == $p)' "$at.json" >/dev/null || why="$why; $new or port $port is missing"
            [ -z "${last:-}" ] || jq -e --arg n "$last" 'any(.processes[]; .name == $n) | not' "$at.json" >/dev/null || why="$why; $last is still said to run"
        fi
        last=$new
        if [ -z "$why" ]; then same=$((same + 1)); else echo "$image round $n: $why" | tee -a "$out/result"; fi
    done
    unset last
    echo "$image: $same of $rounds, $(tail -1 "$at.before.compared"); the machine did not answer $silent times" | tee -a "$out/result"
    { vx machine stop "$machine" --force --wait; vx machine remove "$machine" --disks boot; } >/dev/null 2>&1
done
python3 "$here/between.py" "$out"
echo KNOWNDONE
