#!/bin/bash
# Compiles types/types.c in the unchanged tree build-guest-kernel.sh made.
# usage (root): build-types.sh WORK   -> WORK/out/{types.elf,vmlinux}
set -euo pipefail
root=$1/noble here=$(cd "$(dirname "$0")" && pwd)
rm -rf "$root/build/types"; cp -r "$here/types" "$root/build/types"
systemd-nspawn -q -D "$root" --private-network --chdir=/build/types sh -c '
    make -s -C /build/plain/linux-6.18.66 M=/build/types types.o &&
    ld -e 0 --unresolved-symbols=ignore-all -o types.elf types.o'
mkdir -p "$1/out"
cp "$root/build/types/types.elf" "$1/out/"
cp "$root/build/plain/linux-6.18.66/vmlinux" "$1/out/vmlinux"
cp "$root/build/plain/linux-6.18.66/System.map" "$1/out/"
chmod a+r "$1"/out/*
