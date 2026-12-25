#!/bin/bash
# What capture and show must refuse. A STAND-IN for vx answers here (stand-in/vx),
# not virtax: these are tests of plainsight's own rules.
# usage: manifest-rules.sh MANIFEST-FILE   (one that plainsight capture wrote)
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); from=$1
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
STUB=$(mktemp -d); export STUB PATH=$here/stand-in:$PATH PLAINSIGHT_MANIFESTS=$STUB/m; trap 'rm -rf "$STUB"' EXIT
mkdir "$STUB/m"; cp "$from" "$STUB/m/"; hash=$(basename "$from" .json); point=$(jq -r .point "$from"); failed=0
labels() { jq -n --arg h "$1" --arg o "$2" '{labels: (if $h == "" then {} else {"plainsight.manifest": $h, "plainsight.of": $o} end)}' >"$STUB/point.json"; }
# expect NAME EXIT WORDS COMMAND...
expect() {
    local name=$1 want=$2 words=$3; shift 3
    said=$("$@" 2>&1); code=$?
    if [ $code = "$want" ] && grep -q "$words" <<<"$said"; then echo "ok   $name"; else echo "FAIL $name: exit $code, $said"; failed=1; fi
}
expect "a machine with a guest service is not captured" 1 "before-capture hook" "$plainsight" capture served
grep -qE "pause|capture" "$STUB/calls" && { echo "FAIL it was paused or captured all the same"; failed=1; }
labels "$hash" "$point"; expect "the right manifest is shown" 0 "$point, captured of" "$plainsight" show "$point"
expect "labels carried over to another point are refused" 1 "manifest of another point" "$plainsight" show pnt_ffffffffffffffffffff
labels "../../../etc/passwd" "$point"; expect "a label that is a path is refused" 1 "is not a hash" "$plainsight" show "$point"
labels "" ""; expect "without a label it is found by its hash" 0 "$point, captured of" "$plainsight" show "$point"
sed -i '0,/sent-alpha/s//sent-alphb/' "$STUB/m/$hash.json"
expect "a changed one is not found without a label" 1 "has no manifest" "$plainsight" show "$point"
labels "$hash" "$point"; expect "a changed one is refused" 1 "was changed" "$plainsight" show "$point"
exit $failed
