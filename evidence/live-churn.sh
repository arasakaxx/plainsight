#!/bin/bash
# Reads a machine many times without pausing it, while it starts and ends
# processes at different rates, and counts how often plainsight could not
# vouch for its answer. In each answer all processes that were there all
# along have to be found, by id and name.
# usage: live-churn.sh MACHINE-ID OUT-DIR READINGS-OF-EACH
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); machine=$1 out=$2 readings=$3
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/churn.jsonl"
"$plainsight" ps "$machine" --json 2>/dev/null | jq -c '[.processes[] | select(.kernel_thread | not) | "\(.pid) \(.name)"]' >"$out/steady.json"
echo "$(jq length "$out/steady.json") processes that stay"
for way in none:: slow:'sleep 0.5' quick:'true'; do
    name=${way%%:*} pause=${way#*:}; job=
    if [ $name != none ]; then
        # It ends by itself once the file is there.
        vx machine exec "$machine" -- sh -c "rm -f /tmp/enough; n=0; while [ ! -e /tmp/enough ]; do /bin/true; $pause; n=\$((n + 1)); done; echo \$n" >"$out/$name.started" 2>/dev/null & job=$!
        sleep 4
    fi
    began=$(date +%s%N)
    for n in $(seq "$readings"); do
        timeout 60 "$plainsight" ps "$machine" --live --json >"$out/live.json" 2>"$out/live.err"; code=$?
        jq -c --arg w $name --argjson c $code --slurpfile steady "$out/steady.json" '
            [.processes[] | "\(.pid) \(.name)"] as $all | {way: $w, exit: $c, agreed: .how.walks.agreed, walks: .how.walks.walks,
            in_doubt: .how.walks.in_doubt, ms: .how.read_ms, missed: ($steady[0] - $all), doubts: .doubts}' "$out/live.json" >>"$out/churn.jsonl" || echo "NO ANSWER ($code): $(tail -1 "$out/live.err")"
    done
    took=$((($(date +%s%N) - began) / 1000000))
    if [ -n "$job" ]; then vx machine exec "$machine" -- touch /tmp/enough; wait $job; fi
    jq -rs --arg w $name --arg t $took --arg s "$(tail -1 "$out/$name.started" 2>/dev/null)" 'map(select(.way == $w)) | sort_by(.ms) |
        "\($w): \(length) readings in \($t) ms, loop ran \($s) times; vouched for \(map(select(.agreed)) | length), DOUBT \(map(select(.exit == 3)) | length); walks \(map(.walks) | add), of which contradicted themselves \(map(.in_doubt) | add); median \(.[length / 2 | floor].ms | round) ms; a process that stayed was missed in \(map(select(.missed != [])) | length)"' "$out/churn.jsonl"
done
echo CHURNDONE
