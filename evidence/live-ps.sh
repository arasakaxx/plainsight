#!/bin/bash
# Compares plainsight with a live machine: asks the machine what it runs, reads
# the same from its memory while it is paused, and asks again.
# usage: live-ps.sh MACHINE-ID OUT-DIR ROUNDS   (vx signed in, sudo without a password)
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
machine=$1 out=$2 rounds=$3
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"
silent=0
# The machine may not answer in time on a busy host: it is asked again, and
# how often that was is said at the end.
ask() {
    for _ in 1 2 3; do
        vx machine exec "$machine" -- sh -c "$(cat "$here/truth.sh")" >"$1" && [ -s "$1" ] && return
        silent=$((silent + 1))
    done
}
same=0
for n in $(seq "$rounds"); do
    ask "$out/$n.before"
    "$plainsight" ps "$machine" --json >"$out/$n.json" 2>"$out/$n.note"; echo "round $n: exit $?, $(tail -1 "$out/$n.note")"
    phase=$(vx machine get "$machine" --json | jq -r '.phase // .machine.phase')
    ask "$out/$n.after"
    [ "$phase" = running ] || echo "NOT RUNNING AFTERWARDS: $phase"
    if python3 "$here/compare.py" "$out/$n.json" "$out/$n.before" && python3 "$here/compare.py" "$out/$n.json" "$out/$n.after"; then same=$((same + 1)); fi
done
echo "$same of $rounds rounds the same; the machine did not answer $silent times"
[ "$same" = "$rounds" ]
