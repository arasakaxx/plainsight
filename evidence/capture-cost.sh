#!/bin/bash
# How long a machine stands still for a capture: by itself, and with a manifest.
# Told by a busy program inside, which cannot run meanwhile (hundredths of a
# second, no finer), and for plainsight also by its own clock.
# usage: capture-cost.sh MACHINE-ID OUT-DIR ROUNDS
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); machine=$1 out=$2 rounds=$3
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/capture.jsonl"
for n in $(seq "$rounds"); do for way in plain manifest waiting; do
    vx machine exec "$machine" -- sh -c "$(cat "$here/gap-inside.sh")" gap 10 >"$out/inside" 2>/dev/null & job=$!
    sleep 4; how=null
    if [ $way = plain ]; then
        point=$(vx machine capture "$machine" --name cost-test --json 2>/dev/null | jq -r .id)
    else
        # "waiting" resumes with --wait, as plainsight first did.
        [ $way = waiting ] && export PLAINSIGHT_RESUME_WAITS=1 || unset PLAINSIGHT_RESUME_WAITS
        "$plainsight" capture "$machine" --name cost-test --json >"$out/made.json" 2>/dev/null
        point=$(jq -r .point "$out/made.json"); how=$(jq -c '{held_ms: .how.held_ms, read_ms: .how.read_ms}' "$out/made.json")
    fi
    wait $job
    jq -nc --arg w $way --arg p "$point" --argjson h "${how:-null}" --arg i "$(tail -1 "$out/inside")" '{way: $w, point: $p, most_cs: ($i | split(" ")[0] | tonumber?), how: $h}' | tee -a "$out/capture.jsonl"
    vx point remove "$point" >/dev/null 2>&1
done; done
echo COSTDONE
