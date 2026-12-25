#!/usr/bin/env python3
"""What reading a machine does to it and to the process that runs it, by two
ways of reading the same pages: the host module's `read`, as plainsight does,
and /proc/PID/mem of the machine's VMM, which is what one would use without it.

usage (root): state.py MACHINE-ID PAGES-FILE module|proc [SECONDS]
PAGES-FILE is what `plainsight ps MACHINE --keep` wrote: which pages to read.
With SECONDS it reads them again and again for that long. Prints one line of
JSON.
"""
import glob
import json
import os
import struct
import subprocess
import sys
import time

machine, pages_file, way = sys.argv[1:4]
broker = os.environ.get("BROKER", "/usr/local/bin/plainsight-broker")


def vmm():
    """The VMM of the machine: the one that has the machine's tap open."""
    tap = json.load(open("/var/lib/virtax/worker/held.json"))[machine]["taps"][0]
    for info in glob.glob("/proc/[0-9]*/fdinfo/*"):
        try:
            if not any(line.split() == ["iff:", tap] for line in open(info)):
                continue
            pid = int(info.split("/")[2])
            found = [line.split() for line in open(f"/proc/{pid}/maps") if "/dev/virtax-memory" in line]
        except OSError:
            continue
        if found:
            return pid, found
    raise SystemExit(f"no VMM has {tap} and the memory of {machine}")


pid, maps = vmm()
data = open(pages_file, "rb").read()
size, flags, count = struct.unpack_from("<QQQ", data, 8)
offsets = struct.unpack_from(f"<{count}Q", data, 32)


class Broker:
    def __init__(self):
        self.p = subprocess.Popen([broker, machine], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        (regions,) = struct.unpack("<I", self.p.stdout.read(4))
        self.p.stdout.read(136 * regions)

    def ask(self, kind, offset, pages):
        self.p.stdin.write(struct.pack("<BIQI", kind, 0, offset, pages))
        self.p.stdin.flush()
        assert self.p.stdout.read(1) == b"\0"

    def own(self):
        self.ask(2, 0, 0)
        (runs,) = struct.unpack("<I", self.p.stdout.read(4))
        return sum(struct.unpack("<QQ", self.p.stdout.read(16))[1] for _ in range(runs)) // 4096

    def page(self, offset):
        self.ask(1, offset, 1)
        return self.p.stdout.read(4096)


def rollup():
    kept = {}
    for line in open(f"/proc/{pid}/smaps_rollup"):
        word = line.split()
        if word[0] in ("Rss:", "Pss:"):
            kept[word[0][:-1].lower() + "_kb"] = int(word[1])
    # Fields 10 and 12 of stat, counted after the name in brackets.
    stat = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return kept | {"minor_faults": int(stat[7]), "major_faults": int(stat[9])}


asked = Broker()
before = rollup() | {"own_layer": asked.own()}
seconds = float(sys.argv[4]) if len(sys.argv) > 4 else 0
spans = [(int(m[0].split("-")[0], 16), int(m[0].split("-")[1], 16), int(m[2], 16)) for m in maps]
memory = open(f"/proc/{pid}/mem", "rb", buffering=0) if way == "proc" else None
began, reads = time.monotonic(), 0
while reads == 0 or time.monotonic() - began < seconds:
    for offset in offsets:
        if way == "module":
            asked.page(offset)
        else:
            start, _, at = next(s for s in spans if s[2] <= offset < s[2] + s[1] - s[0])
            memory.seek(start + offset - at)
            assert len(memory.read(4096)) == 4096
    reads += 1
took = time.monotonic() - began
after = rollup() | {"own_layer": asked.own()}
print(json.dumps({"way": way, "pages": count, "reads": reads, "ms": round(took * 1e3, 1)} | {k: [before[k], after[k]] for k in before}))
