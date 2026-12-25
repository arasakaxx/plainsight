#!/bin/bash
# Checks who may let a paused machine go. usage: pause-rules.sh MACHINE-ID
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); machine=$1
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
phase() { vx machine get "$machine" --json | jq -r '.phase // .machine.phase'; }
failed=0
check() { if [ "$2" = "$3" ]; then echo "ok: $1: $2"; else echo "FAILED: $1: $2, not $3"; failed=1; fi; }

check "at first" "$(phase)" running
"$plainsight" ps "$machine" >/dev/null 2>&1; check "after ps of a running machine" "$(phase)" running
vx machine pause "$machine" --wait >/dev/null 2>&1; check "paused by someone else" "$(phase)" paused
"$plainsight" ps "$machine" 2>&1 >/dev/null | tail -1; check "after ps of a paused machine" "$(phase)" paused
vx machine resume "$machine" --wait >/dev/null 2>&1; check "resumed by its owner" "$(phase)" running

# Killed while it holds the machine: a dump takes long enough to be caught.
"$plainsight" dump "$machine" /dev/shm/killed.raw >/dev/null 2>&1 & pid=$!
for _ in $(seq 100); do [ "$(phase)" = paused ] && break; sleep 0.05; done
check "while it dumps" "$(phase)" paused
kill -9 $pid; wait $pid 2>/dev/null
sleep 3; check "3 s after it was killed" "$(phase)" running

# Held for longer than is allowed: let go, and said.
PLAINSIGHT_MOST_HELD_MS=300 "$plainsight" dump "$machine" /dev/shm/late.raw >/dev/null 2>/dev/shm/late.note
check "exit of a dump that took too long" $? 1
grep -q "not of one moment" /dev/shm/late.note; check "it says so" $? 0
check "after it" "$(phase)" running
rm -f /dev/shm/killed.raw /dev/shm/late.*
exit $failed
