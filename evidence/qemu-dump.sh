#!/bin/bash
# Boots virtax's guest kernel under QEMU and saves its memory with the ids the
# guest itself saw, for what this host's machines cannot show: five-level page
# tables (-cpu max under TCG) and page-table isolation.
# usage: qemu-dump.sh KERNEL NAME CPU "KERNEL ARGUMENTS"   (needs busybox-static)
set -euo pipefail
kernel=$1 name=$2 cpu=$3 extra=$4
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mkdir -p "$work/root/bin" "$work/root/proc" "$work/root/tmp"
cp /bin/busybox "$work/root/bin/"
cp "$(dirname "$0")/sentinel.sh" "$work/root/sentinel.sh"
cp "$(dirname "$0")/truth.sh" "$work/root/truth.sh"
cat >"$work/root/init" <<'I'
#!/bin/busybox sh
/bin/busybox --install -s /bin
export PATH=/bin
mkdir -p /dev; mount -t devtmpfs dev /dev; mount -t proc proc /proc
mkdir -p /etc; echo 'root:x:0:0::/:/bin/sh
nobody:x:65534:65534::/:/bin/sh' >/etc/passwd
sh /sentinel.sh &
sleep 8
echo 1 >/proc/sys/kernel/printk   # or the kernel's lines land among these
echo "== truth"
sh /truth.sh
echo "== end"
# Nothing is started from here on: what was said stays true.
wait
I
chmod 755 "$work/root/init"
(cd "$work/root" && find . | cpio -o -H newc --quiet | gzip -1 >"$work/initramfs")
mkfifo "$work/in"
timeout 600 qemu-system-x86_64 -accel tcg -cpu "$cpu" -m 1024 -smp 2 -kernel "$kernel" -initrd "$work/initramfs" \
    -append "console=ttyS0 $extra" -nographic -no-reboot -serial "file:$work/serial" -monitor stdio <"$work/in" >"$work/monitor" &
exec 9>"$work/in"
for _ in $(seq 300); do grep -q "== end" "$work/serial" 2>/dev/null && break; sleep 1; done
sleep 4
echo stop >&9
echo "pmemsave 0 0x40000000 \"$PWD/$name.raw\"" >&9
echo "info registers" >&9
echo quit >&9
wait
sed -n '/== truth/,/== end/p' "$work/serial" | tr -d '\r' | grep -v == >"$name.truth"
grep -m1 "CR3" "$work/monitor" | tr -d '\r' | tee "$name.cr"
grep -iE "isolation|Linux version" "$work/serial" | tr -d '\r'
cp "$work/serial" "$name.serial"; ls -ls "$name.raw"; wc -l "$name.truth"
