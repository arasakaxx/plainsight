#!/usr/bin/env python3
"""Scores the rounds known-answer.sh kept, in two ways. usage: between.py OUT-DIR

strict: all plainsight says is what the machine said before the reading, and
also what it said after it. A program that goes back and forth between running
and sleeping fails this without anything being wrong.

between: whatever plainsight says is what the machine said before OR after. A
thing that differs from both sides is an error; so is any doubt, a missing
sentinel, or a process or port of the round that is missing or left over.
"""
import collections
import glob
import re
import sys

out = sys.argv[1]
other = {}
for line in open(f"{out}/result"):
    found = re.match(r"(\S+) round (\d+): (.*)", line)
    if found:
        name = re.sub("[:.]", "-", found[1].rsplit("/", 1)[1])
        left = [part for part in found[3].split("; ") if part.strip("; ") and "DIFFERENT from the machine" not in part]
        other[name, found[2]] = left


def differs(path):
    kept = set()
    for line in open(path):
        if line.startswith("DIFFERS"):
            kept.add(("process", line.split()[1]))
        elif " DIFFERS " in line:
            kept.add(re.sub(r" only \w+ (machine )?says$", "", line.strip()))
    last = line
    return kept, "3 sentinels the same" in last, last.rstrip().endswith("THE SAME")


score = collections.OrderedDict()
for path in sorted(glob.glob(f"{out}/*.before.compared")):
    name, n = path.rsplit("/", 1)[1].removesuffix(".before.compared").rsplit(".", 1)
    (before, sentinels, same), (after, sentinels2, same2) = differs(path), differs(path.replace(".before.", ".after."))
    wrong = [str(x) for x in before & after] + other.get((name, n), []) + ([] if sentinels and sentinels2 else ["a sentinel is missing"])
    total = score.setdefault(name, [0, 0, 0])
    total[0] += 1
    total[1] += same and same2 and not other.get((name, n))
    total[2] += not wrong
    if wrong:
        print(f"{name} round {n}: WRONG on both sides: {wrong}")
print(f"{'image':<22} rounds strict between")
for name, (rounds, strict, between) in score.items():
    print(f"{name:<22} {rounds:>6} {strict:>6} {between:>7}")
print(f"{'all':<22} {sum(s[0] for s in score.values()):>6} {sum(s[1] for s in score.values()):>6} {sum(s[2] for s in score.values()):>7}")
sys.exit(any(s[0] != s[2] for s in score.values()))
