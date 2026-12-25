#!/bin/bash
# One point, COUNT machines started from it, each made to do one known thing;
# then what `plainsight family` says of each is checked against what it did.
# usage: family.sh SOURCE-MACHINE-ID OUT-DIR [COUNT]
# The source runs sentinel.sh. The machines made are left for a look around;
# their ids are in OUT-DIR/forks.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); source=$1 out=$2 count=${3:-8}
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"; : >"$out/forks"
truth() {
    for _ in 1 2 3 4 5; do
        vx machine exec "$1" -- sh -c "$(cat "$here/truth.sh")" >"$2" && [ -s "$2" ] && return
    done
    echo "$1 did not answer"
}

point=$("$plainsight" capture "$source" --name family-test 2>"$out/capture.note") || { cat "$out/capture.note"; exit 1; }
tail -1 "$out/capture.note"
"$plainsight" show "$point" --json >"$out/manifest.json" || exit 1
vx point wait "$point" >/dev/null 2>&1
disk=$(vx point get "$point" --json | jq -r '.disks[] | select(.name == "boot") | .disk')
mapfile -t nets < <(vx point get "$point" --json | jq -r '.shape.devices[] | select(.kind == "net") | "--net", "\(.name)=\(.network)"')
for n in $(seq "$count"); do
    copy=$(vx disk copy "$disk" --name "family-$n" --json | jq -r .id); vx disk wait "$copy" >/dev/null 2>&1
    answer=$(vx machine create "$copy" --point "$point" --name "family-$n" "${nets[@]}" --wait --json 2>/dev/null)
    id=$(jq -r '.id // empty' <<<"$answer"); [ -n "$id" ] && echo "$id" >>"$out/forks" || echo "machine $n was not made: $answer"
done
mapfile -t forks <"$out/forks"
echo "${#forks[@]} machines started from $point"
[ ${#forks[@]} -gt 0 ] || exit 1

# Before anything is done in it, the first machine must see what the manifest says.
truth "${forks[0]}" "$out/first.truth"
echo "the first machine against the point's manifest:"
python3 "$here/compare.py" "$out/manifest.json" "$out/first.truth"; first=$?

# name of the process started; or ended; the port opened; or closed
does=(
    'true'
    'printf "#!/bin/sh\nsleep 100000\n" >/tmp/s/new-two; chmod 755 /tmp/s/new-two; setsid /tmp/s/new-two </dev/null >/dev/null 2>&1 &'
    'kill -9 $(pgrep "^sent-alpha$")'
    'setsid nc -l -p 6004 </dev/zero >/dev/null 2>&1 &'
    'kill -9 $(pgrep -f "^nc -u -l -p 5003")'
    'setsid nc -u -l -p 6006 </dev/zero >/dev/null 2>&1 &'
    'setsid su -s /bin/sh nobody -c "exec sleep 77777" </dev/null >/dev/null 2>&1 &'
    'kill -9 $(pgrep "^sent-bravo$"); setsid /tmp/s/sent-bravo </dev/null >/dev/null 2>&1 &'
)
for n in "${!forks[@]}"; do
    vx machine exec "${forks[$n]}" -- sh -c "${does[$n]}"$'\n'"sleep 1" >"$out/$((n + 1)).did" 2>&1 || echo "machine $((n + 1)): the exec failed: $(cat "$out/$((n + 1)).did")"
done
"$plainsight" family "$point" --json >"$out/family.json" 2>"$out/family.note"; echo "family: exit $?, $(tail -1 "$out/family.note")"
for n in "${!forks[@]}"; do
    truth "${forks[$n]}" "$out/$((n + 1)).truth"
done
python3 "$here/family.py" "$out"; checked=$?

# A machine captured since has a new layer of its own, in which what it did
# before is not: it must be read whole, and still be said to differ.
echo "machine 2 is captured by itself, and the family read again:"
vx machine capture "${forks[1]}" --name family-again >/dev/null 2>&1
"$plainsight" family "$point" --json >"$out/family.json" 2>"$out/family.note"
python3 "$here/family.py" "$out"; again=$?
echo "$point" >"$out/point"
exit $((first || checked || again))
