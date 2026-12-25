#!/bin/bash
# How long a busy program inside a machine is kept from running at most, in 8 s,
# while the machine is read over and over: not at all, by the host module, by
# /proc/PID/mem, and by plainsight with its pause. /proc/uptime counts
# hundredths of a second, no finer. The order changes from round to round.
# usage: gap.sh MACHINE-ID OUT-DIR ROUNDS
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); machine=$1 out=$2 rounds=$3
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/gap.jsonl"
"$plainsight" ps "$machine" --live --keep "$out/gap.pages" >/dev/null 2>&1 || exit 1
ways=(none module proc pause)
for n in $(seq "$rounds"); do for k in 0 1 2 3; do
    way=${ways[$(((n + k) % 4))]}; : >"$out/reads"
    case $way in
        none) sleep 12 & ;;
        pause) (end=$((SECONDS + 12)); while [ $SECONDS -lt $end ]; do "$plainsight" ps "$machine" 2>&1 >/dev/null | grep -o 'held still for [0-9]*' >>"$out/reads"; sleep 1; done) & ;;
        *) sudo python3 "$here/state.py" "$machine" "$out/gap.pages" $way 12 >"$out/reads" & ;;
    esac
    job=$!; sleep 1
    inside=$(vx machine exec "$machine" -- sh -c "$(cat "$here/gap-inside.sh")" gap 8 2>/dev/null | tail -1)
    wait $job
    case $way in none) reads=0 ;; pause) reads=$(wc -l <"$out/reads") ;; *) reads=$(jq .reads "$out/reads") ;; esac
    jq -nc --arg w $way --argjson r "$reads" --arg i "$inside" '{way: $w, reads: $r, most_cs: ($i | split(" ")[0] | tonumber?), turns: ($i | split(" ")[1] | tonumber?)}' | tee -a "$out/gap.jsonl"
done; done
echo GAPDONE
