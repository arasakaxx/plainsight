#!/bin/bash
# Builds the virtax 0.1.21 oci guest kernel twice from kernel.org source, in an
# Ubuntu 24.04 chroot with the packages of the snapshot that virtax's own
# builder names:
#   1. unchanged, to show that the environment makes the pinned bzImage;
#   2. with the same configuration plus DWARF, for the offsets and System.map.
# No BTF is turned on: DEBUG_INFO_BTF_MODULES would add fields to struct module.
#
# usage (root, on a disposable machine):
#   build-guest-kernel.sh WORK DELTA CONFIG
# DELTA and CONFIG are guest/linux/configs/6.18.66/x86-64.{delta,config} from
# the virtax repository at v0.1.21.
set -euo pipefail
work=$1 delta=$2 kept=$3
version=6.18.66
sha=ec20b4abccab56c0656ae93aa869d650b3436edb6a88cf557b66fb44911811a9
pin=272533abfd9e03c438644331abd9390ddfda771116cf53d9ecd40c7c2d48ce50
snapshot=https://snapshot.ubuntu.com/ubuntu/20261201T000000Z
root=$work/noble
mkdir -p "$work"
say() { printf '%s %s\n' "$(date -u +%T)" "$*"; }

if [ ! -f "$root/.ready" ]; then
    say "debootstrap noble from $snapshot"
    rm -rf "$root"
    debootstrap --variant=minbase --components=main,universe \
        --include=ca-certificates noble "$root" "$snapshot"
    printf 'deb %s %s main universe\n' "$snapshot" noble "$snapshot" noble-updates \
        "$snapshot" noble-security >"$root/etc/apt/sources.list"
    chroot "$root" sh -c 'export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq && apt-get dist-upgrade -y -qq &&
        apt-get install -y -qq --no-install-recommends gcc make bc bison flex perl python3 \
            libc6-dev libssl-dev libelf-dev xz-utils'
    touch "$root/.ready"
fi
chroot "$root" gcc --version | head -1

archive=$work/linux-$version.tar.xz
[ -f "$archive" ] || curl -fsSL --retry 3 -o "$archive" \
    "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$version.tar.xz"
echo "$sha  $archive" | sha256sum --check
mkdir -p "$root/build"
cp "$delta" "$root/build/delta"

inside() { # DIR COMMAND...
    local dir=$1; shift
    systemd-nspawn -q -D "$root" --private-network --chdir="/build/$dir/linux-$version" \
        --setenv=KBUILD_BUILD_USER=virtax --setenv=KBUILD_BUILD_HOST=virtax \
        --setenv=KBUILD_BUILD_VERSION=1 --setenv=KBUILD_BUILD_TIMESTAMP="$stamp" "$@"
}
for kind in plain dwarf; do
    tree=$root/build/$kind/linux-$version
    if [ ! -f "$tree/Makefile" ]; then
        mkdir -p "$root/build/$kind"
        tar -xJf "$archive" -C "$root/build/$kind"
    fi
    stamp=$(date -u -d "@$(stat -c %Y "$tree/Makefile")")
    say "$kind: configure"
    inside $kind make -s x86_64_defconfig
    inside $kind scripts/kconfig/merge_config.sh -m -Q .config /build/delta >/dev/null
    inside $kind make -s olddefconfig
    inside $kind make -s mod2noconfig
    cmp "$tree/.config" "$kept" && say "$kind: configuration is the kept one"
    if [ $kind = dwarf ]; then
        inside $kind scripts/config -d DEBUG_INFO_NONE -e DEBUG_INFO_DWARF5 -d DEBUG_INFO_REDUCED -d DEBUG_INFO_BTF
        inside $kind make -s olddefconfig
        diff "$kept" "$tree/.config" || true
    fi
    say "$kind: build"
    if [ $kind = plain ]; then inside $kind make -s -j"$(nproc)" all; else inside $kind make -s -j"$(nproc)" vmlinux; fi
    say "$kind: built"
done
plain=$root/build/plain/linux-$version
got=$(sha256sum <"$plain/arch/x86/boot/bzImage" | cut -d' ' -f1)
if [ "$got" = "$pin" ]; then say "bzImage REPRODUCED: $got"; else say "bzImage DIFFERS: $got, pinned $pin"; fi
mkdir -p "$work/out"
cp "$plain/System.map" "$work/out/System.map.plain"
cp "$plain/vmlinux" "$work/out/vmlinux.plain"
cp "$root/build/dwarf/linux-$version/System.map" "$work/out/System.map.dwarf"
cp "$root/build/dwarf/linux-$version/vmlinux" "$work/out/vmlinux.dwarf"
say done
