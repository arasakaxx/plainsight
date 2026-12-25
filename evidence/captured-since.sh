#!/bin/bash
# A machine of a family is captured by itself, and the family read at once,
# while the worker's own record may still be behind. usage: captured-since.sh
# OUT-DIR ROUNDS   (OUT-DIR as family.sh left it, its machines still running)
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); out=$1 rounds=$2 right=0
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mapfile -t forks <"$out/forks"; point=$(cat "$out/point")
for n in $(seq "$rounds"); do
    k=$(((n - 1) % (${#forks[@]} - 2) + 2))
    vx machine capture "${forks[$k]}" --name family-since >/dev/null 2>&1
    "$plainsight" family "$point" --json >"$out/family.json" 2>"$out/family.note"
    if python3 "$here/family.py" "$out" >"$out/since.$n"; then right=$((right + 1)); else cat "$out/since.$n"; fi
    echo "round $n, machine $((k + 1)) captured: $(grep -c 'read whole' "$out/since.$n") read whole, $(tail -1 "$out/since.$n")"
done
echo "$right of $rounds rounds right"
