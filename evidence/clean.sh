#!/bin/bash
# Removes the machines family.sh made, with their boot disks, and its points.
for m in $(vx machine list --json | jq -r '.machines[] | select(.name | test("^family-[0-9]+$")) | .id'); do
    vx machine stop "$m" --force --wait; vx machine remove "$m" --disks boot
done >/dev/null 2>&1
for p in $(vx point list --json | jq -r '.points[] | select(.name | startswith("family-")) | .id'); do vx point remove "$p"; done >/dev/null 2>&1
vx machine list
