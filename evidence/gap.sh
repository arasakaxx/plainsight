#!/bin/sh
# Runs inside a machine for SECONDS: how long a busy program there was kept
# from running at most, in hundredths of a second. usage: gap.sh SECONDS
now() { read -r u _ </proc/uptime; u=${u%.*}${u#*.}; }
now; end=$((u + $1 * 100)); last=$u; most=0; turns=0
while [ "$u" -lt "$end" ]; do
    now; d=$((u - last)); last=$u; turns=$((turns + 1))
    [ "$d" -gt "$most" ] && most=$d
done
echo "$most $turns"
