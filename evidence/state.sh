#!/bin/bash
# What reading costs a machine, in three states: just booted, started from a
# point 2 s ago, and paused; by the host module and by /proc/PID/mem. Each
# number is of a machine nothing had read before.
# usage: state.sh SOURCE-MACHINE BOOT-DISK OUT-DIR [EACH]
# The source runs sentinel.sh; BOOT-DISK is a busybox image's.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); source=$1 image=$2 out=$3 each=${4:-3}
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/state.jsonl"
made() { [[ "$1" == mch_* ]] || { echo "no machine was made"; exit 1; }; }
point=$("$plainsight" capture "$source" --name state-test 2>/dev/null); [[ "$point" == pnt_* ]] || { echo "no point was captured"; exit 1; }
vx point wait "$point" >/dev/null 2>&1
disk=$(vx point get "$point" --json | jq -r '.disks[] | select(.name == "boot") | .disk')
mapfile -t nets < <(vx point get "$point" --json | jq -r '.shape.devices[] | select(.kind == "net") | "--net", "\(.name)=\(.network)"')
remove() { { vx machine stop "$1" --force --wait; vx machine remove "$1" --disks boot; } >/dev/null 2>&1; }
copy() { local d; d=$(vx disk copy "$1" --name family-state --json | jq -r .id); vx disk wait "$d" >/dev/null 2>&1; echo "$d"; }
# The pages to read come from another machine of the same kind, so that
# finding them does not touch the one that is measured.
pages_of() { "$plainsight" ps "$1" --live --keep "$2" >/dev/null 2>&1; }
measure() { sudo python3 "$here/state.py" "$1" "$2" "$3" | jq -c --arg s "$4" '{state: $s} + .' | tee -a "$out/state.jsonl"; }

fork() { vx machine create "$(copy "$disk")" --point "$point" --name family-9 "${nets[@]}" --wait --json 2>/dev/null | jq -r .id; }
first=$(fork); made "$first"; pages_of "$first" "$out/fork.pages"; remove "$first"
for n in $(seq "$each"); do for way in module proc; do
    m=$(fork); made "$m"; sleep 2; measure "$m" "$out/fork.pages" $way "just forked"; remove "$m"
    m=$(fork); made "$m"; sleep 2; vx machine pause "$m" --wait >/dev/null 2>&1; measure "$m" "$out/fork.pages" $way paused; remove "$m"
done; done

boot() {
    local m; m=$(vx machine create "$(copy "$image")" --name family-8 --memory 512M "${nets[@]}" --command sh --wait --json -- -c "$(cat "$here/sentinel.sh")" 2>/dev/null | jq -r .id)
    for _ in $(seq 100); do vx machine logs "$m" 2>/dev/null | grep -q READY && break; sleep 2; done; echo "$m"
}
# Where a kernel lies differs from boot to boot, so here the pages are found in
# the machine itself, by the module, whose reading is shown to change nothing.
for n in $(seq "$each"); do for way in module proc; do
    m=$(boot); made "$m"; pages_of "$m" "$out/boot.pages"; measure "$m" "$out/boot.pages" $way "just booted"; remove "$m"
done; done
vx point remove "$point" >/dev/null 2>&1
echo STATEDONE
