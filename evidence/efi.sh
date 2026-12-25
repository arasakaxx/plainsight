#!/bin/bash
# Compares plainsight with an efi machine, which has a kernel of its own and
# no guest agent: the machine is asked over one SSH connection, kept open, by
# one root shell, which alone is left out of what is compared.
# usage: efi.sh MACHINE-ID OUT-DIR ROUNDS USER@ADDRESS KEY
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
machine=$1 out=$2 rounds=$3 where=$4 key=$5
plainsight=${PLAINSIGHT:-$here/../target/x86_64-unknown-linux-musl/release/plainsight}
mkdir -p "$out"
coproc shell { ssh -i "$key" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR "$where" sudo sh; }
run() { # COMMANDS: runs them in that shell and prints what they say
    printf '%s\necho end-of-answer\n' "$1" >&"${shell[1]}"
    while IFS= read -r -t 120 line <&"${shell[0]}"; do [ "$line" = end-of-answer ] && return; printf '%s\n' "$line"; done
    echo "the machine did not answer" >&2; exit 1
}
# Known processes, ports and a module, made by this test.
run 'mkdir -p /tmp/s; for n in alpha bravo charlie; do printf "#!/bin/sh\nsleep 100000\n:\n" >/tmp/s/sent-$n; chmod +x /tmp/s/sent-$n; done
pgrep sent-alpha >/dev/null || {
  # With -f they are no children of this shell.
  setsid -f /tmp/s/sent-alpha </dev/null >/dev/null 2>&1
  setsid -f setpriv --reuid=65534 --clear-groups /tmp/s/sent-bravo --with "an argument" </dev/null >/dev/null 2>&1
  setsid -f /tmp/s/sent-charlie </dev/null >/dev/null 2>&1; sleep 1; pkill -STOP sent-charlie
  setsid -f python3 -c "
import socket, time
t = socket.create_server((\"127.0.0.1\", 5001)); six = socket.create_server((\"::\", 5002), family=socket.AF_INET6)
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind((\"0.0.0.0\", 5003)); time.sleep(1e6)" </dev/null >/dev/null 2>&1
  modprobe dummy; sleep 3; }; uname -r; grep PRETTY /etc/os-release'
same=0
for n in $(seq "$rounds"); do
    run "$(cat "$here/truth.sh")" >"$out/$n.before"
    "$plainsight" ps "$machine" --json >"$out/$n.json" 2>"$out/$n.note"; echo "round $n: exit $?, $(tail -1 "$out/$n.note")"
    run "$(cat "$here/truth.sh")" >"$out/$n.after"
    if python3 "$here/compare.py" "$out/$n.json" "$out/$n.before" --whole && python3 "$here/compare.py" "$out/$n.json" "$out/$n.after" --whole; then same=$((same + 1)); fi
done
echo "$same of $rounds rounds the same"
exec {shell[1]}>&-
[ "$same" = "$rounds" ]
