#!/usr/bin/env python3
"""Checks what family.sh made: OUT-DIR/family.json against what each machine did."""
import json
import subprocess
import sys

out = sys.argv[1]
forks = open(f"{out}/forks").read().split()
members = {m["machine"]: m for m in json.load(open(f"{out}/family.json"))}
# What each was made to do: started, ended, opened, closed. A shell that runs
# a script has a `sleep` of its own, which is started and stays behind with it.
expected = [
    ([], [], [], []),
    (["new-two", "sleep"], [], [], []),
    ([], ["sent-alpha"], [], []),
    (["nc"], [], [("tcp", 6004)], []),
    ([], ["nc"], [], [("udp", 5003)]),
    (["nc"], [], [("udp", 6006)], []),
    (["sleep"], [], [], []),
    (["sent-bravo", "sleep"], ["sent-bravo"], [], []),
]
failed = 0
print(f"{'':>3} {'own layer':>9} {'read of it':>10} {'for family':>10} {'known':>6} {'held ms':>8} {'read ms':>8}  kernel      difference")
for n, fork in enumerate(forks):
    member = members.get(fork)
    if not member or member["failed"]:
        print(n + 1, "NOT READ", member and member["failed"])
        failed += 1
        continue
    d = member["difference"]
    said = tuple(sorted(p["name"] for p in d[k]) for k in ("started", "ended")) + tuple(sorted((s["protocol"], s["port"]) for s in d[k]) for k in ("opened", "closed"))
    good = said == expected[n] and not d["renamed"] and not d["loaded"] and not d["unloaded"]
    json.dump({"processes": member["snapshot"]["processes"], "sockets": member["snapshot"]["sockets"], "modules": member["snapshot"]["modules"], "doubts": member["snapshot"]["doubts"]}, open(f"{out}/{n + 1}.json", "w"))
    here = __file__.rsplit("/", 1)[0]
    whole = subprocess.run([sys.executable, f"{here}/compare.py", f"{out}/{n + 1}.json", f"{out}/{n + 1}.truth", "--any-sentinels"], capture_output=True, text=True)
    failed += not good or whole.returncode != 0
    how, pages = member["how"], member["how"].get("family")
    if not pages:
        print(f"{n + 1:>3} read whole: {how['pages_read']} pages; " + ("as made" if good else f"WRONG: {said}, not {expected[n]}") + ", its own view " + ("the same" if whole.returncode == 0 else "DIFFERENT"))
        continue
    print(f"{n + 1:>3} {pages['own_layer']:>9} {pages['read_of_own_layer']:>10} {pages['read_for_the_family']:>10} {pages['known_already']:>6} {how['held_ms']:>8.0f} {how['read_ms']:>8.1f}  {'looked for' if how['looked_for'] else 'known     '}  "
          + ("as made" if good else f"WRONG: {said}, not {expected[n]}") + ", its own view " + ("the same" if whole.returncode == 0 else "DIFFERENT"))
    if whole.returncode:
        print(whole.stdout, whole.stderr[-500:])
others = [m for m in members.values() if m["machine"] not in forks]
print(f"{len(forks) - failed} of {len(forks)} right; the kernel was looked for {sum(m['how']['looked_for'] for m in members.values() if m['how'])} times in {len(members)} machines ({len(others)} of them the source)")
sys.exit(failed != 0)
