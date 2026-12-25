#!/usr/bin/env python3
"""Compares `plainsight ps --json` with what the machine says of itself.

usage: compare.py PLAINSIGHT.json TRUTH [--whole]

TRUTH is what truth.sh printed. Without --whole it was taken in the workload's
pid namespace (vx machine exec): then processes are matched by the id they
have there, and those of the kernel's first namespace, which it cannot see,
are left out. With --whole it was taken in the first namespace, by a shell that
stays: that shell is left out of both.

The asking shell and what it started are left out of TRUTH; a process it left
behind in neither list is not looked for. Everything else must be the same on
both sides: id, parent, user, state, threads and name; and of
each listening TCP and bound UDP socket: address, port, peer, network
namespace, user and the processes that have it open; and of each module:
name, size, users and whether it is live.
"""
import base64
import ipaddress
import json
import re
import sys

whole = "--whole" in sys.argv
answer, truth = [a for a in sys.argv[1:] if not a.startswith("--")]
lines = open(truth, errors="replace").read().split("\n")
asker = int(lines[0].split()[1])
mine = int(lines[0].split("[")[1].rstrip("]"))
said = {}
tables, owners, namespace, modules = [], {}, None, set()
commands = {}
if "commands" in lines:
    cut = lines.index("commands")
    raw = base64.b64decode("".join(lines[cut + 1:]))
    lines = lines[:cut]
    heads = list(re.finditer(rb"(?:^|\n)==> /proc/(\d+)/cmdline <==\n", raw))
    for head, after in zip(heads, heads[1:] + [None]):
        commands[int(head[1])] = raw[head.end():after.start() if after else len(raw)]
for line in filter(None, lines[1:]):
    word = line.split()
    if word[0] == "netns":
        namespace = int(word[1].split("[")[1].rstrip("]"))
        continue
    if word[0] == "module":
        modules.add((word[1], int(word[2]), int(word[3]), word[4] == "Live"))
        continue
    if word[0] == "sock":
        tables.append((namespace, *word[1:]))
        continue
    if word[0] == "open":
        owners.setdefault(int(word[2].split("[")[1].rstrip("]")), set()).add(int(word[1]))
        continue
    pid, parent, uid, state, threads, name = line.split(" ", 5)
    said[int(pid)] = (int(parent), int(uid), state, int(threads), name)
asking = {asker}
while more := {pid for pid, p in said.items() if p[0] in asking} - asking:
    asking |= more
for pid in asking:
    said.pop(pid, None)

answer = json.load(open(answer))
LETTER = dict(running="R", sleeping="S", waiting="D", idle="I", stopped="T", traced="t", zombie="Z", dead="X", other="?")
inner = {0: 0} | {p["pid"]: p["inner_pid"] if p["namespace"] == mine else 0 for p in answer["processes"]}
seen, others = {}, 0
for p in answer["processes"]:
    if not whole and p["namespace"] != mine:
        others += 1
        continue
    pid, parent = (p["pid"], p["parent"]) if whole else (p["inner_pid"], inner.get(p["parent"], 0))
    name, state = p["name"], LETTER[p["state"]]
    seen[pid] = (parent, p["uid"], state, len(p["threads"]), name)
    if p["kernel_thread"] and pid in said:
        # A worker's task has a short name, and /proc adds what it does; it
        # also comes and goes between running and idle.
        there = said[pid]
        if there[4].startswith(name):
            name = there[4]
        if {state, there[2]} <= {"R", "I", "S", "D"}:
            state = there[2]
        seen[pid] = (parent, p["uid"], state, len(p["threads"]), name)

if whole:
    # Here the shell that asks stays, so it is in the memory too.
    seen = {pid: p for pid, p in seen.items() if pid not in asking}

failed = bool(answer["doubts"])
for doubt in answer["doubts"]:
    print("DOUBT", doubt)
for pid in sorted(said.keys() | seen.keys()):
    if said.get(pid) != seen.get(pid):
        failed = True
        print("DIFFERS", pid, "the machine says", said.get(pid), "- plainsight says", seen.get(pid))


def address(text):
    """An address as /proc/net has it: words of the machine's own order."""
    ip, port = text.split(":")
    words = b"".join(bytes.fromhex(ip[i : i + 8])[::-1] for i in range(0, len(ip), 8))
    return str(ipaddress.ip_address(words)), int(port, 16)


there = set()
for namespace, table, local, remote, state, uid, inode in tables:
    if table.startswith("tcp") and state != "0A":
        continue
    peer = address(remote)
    pids = tuple(sorted(owners.get(int(inode), set()) - asking))
    there.add((table[:3], *address(local), peer if peer[1] else None, namespace, int(uid), pids))
here = set()
for s in answer["sockets"]:
    pids = tuple(sorted(pid if whole else inner[pid] for pid in s["pids"] if whole or inner[pid]))
    peer = (s["peer"][0], s["peer"][1]) if s.get("peer") else None
    here.add((s["protocol"], s["address"], s["port"], peer, s["namespace"], s["uid"], pids))
# Those of a namespace no process the machine can see is in are not in TRUTH.
unseen = {s for s in here if s[4] not in {t[0] for t in tables} | {int(w.split("[")[1].rstrip("]")) for w in lines if w.startswith("netns")}}
here -= unseen
for one in sorted(there ^ here, key=str):
    failed = True
    print("SOCKET DIFFERS", one, "only the machine says" if one in there else "only plainsight says")
print(f"{len(there)} sockets in the machine, {len(here)} from its memory" + (f", and {len(unseen)} it cannot see" if unseen else ""))
if commands:
    checked = unread = 0
    for p in answer["processes"]:
        if not whole and p["namespace"] != mine:
            continue
        pid = p["pid"] if whole else p["inner_pid"]
        if pid not in commands or pid in asking or p["kernel_thread"]:
            continue
        line, real = p["command"], commands[pid]
        if line.get("unreadable"):
            unread += 1
            print("COMMAND UNREADABLE", pid, p["name"], line["unreadable"])
            continue
        checked += 1
        real = real[:-1] if real.endswith(b"\0") else real
        if "\0".join(line["arguments"]) != real.decode(errors="replace"):
            failed = True
            print("COMMAND DIFFERS", pid, "the machine says", real[:120], "- plainsight says", line)
    print(f"{checked} command lines compared, {unread} unreadable from memory")
if modules:
    for one in sorted(modules ^ {(m["name"], m["size"], m["used"], m["live"]) for m in answer["modules"]}):
        failed = True
        print("MODULE DIFFERS", one)
    print(f"{len(modules)} modules in the machine, {len(answer['modules'])} from its memory")
sentinels = [pid for pid, p in said.items() if p[4].startswith("sent-") and seen.get(pid) == p]
print(f"{len(said)} processes in the machine, {len(seen)} from its memory and {others} it cannot see, {len(sentinels)} sentinels the same: {'DIFFERENT' if failed else 'THE SAME'}")
sys.exit(failed or (len(sentinels) != 3 and "--any-sentinels" not in sys.argv))
