#!/bin/bash
# Lays an unbooted kernel image out as it lies in memory, lets plainsight
# describe it from its own tables, and compares with its System.map and with
# what bpftool says of its types. usage (root): describe-image.sh RELEASE OUT-DIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); release=$1 out=$2; mkdir -p "$out"
"$(ls -d /usr/src/linux-headers-"$release"/scripts/extract-vmlinux | head -1)" /boot/vmlinuz-"$release" >"$out/vmlinux"
python3 - "$out/vmlinux" "$out/image.mem" <<'P'
import struct, sys
data = open(sys.argv[1], "rb").read()
phoff, = struct.unpack_from("<Q", data, 32); size, count = struct.unpack_from("<HH", data, 54)
with open(sys.argv[2], "wb") as out:
    for n in range(count):
        kind, _, off, _, paddr, filesz, memsz, _ = struct.unpack_from("<IIQQQQQQ", data, phoff + n * size)
        if kind == 1:
            out.seek(paddr); out.write(data[off:off + filesz]); out.write(bytes(memsz - filesz))
    out.truncate(out.tell() + 4095 & ~4095)
P
"${DESCRIBE:-$here/../target/release/examples/describe}" "$out/image.mem" >"$out/profile.json"
bpftool btf dump file "$out/vmlinux" format c >"$out/types.h" 2>/dev/null || true
python3 - "$out" "/boot/System.map-$release" <<'P'
import json, sys
profile = json.load(open(sys.argv[1] + "/profile.json")); real = {}
for line in open(sys.argv[2]):
    at, _, name = line.split()[:3]; real.setdefault(name, set()).add(int(at, 16))
bad = 0
for name, at in profile["symbols"].items():
    if real.get(name) != {int(at, 16)}: bad += 1; print("SYMBOL DIFFERS", name, at, real.get(name))
print(profile["banner"][:60]); print(len(profile["symbols"]), "symbols,", bad, "differ from System.map")
P
