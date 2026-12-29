#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

qemu=qemu-system-x86_64
firmware=${OVMF_DIR:-mikanos-build/devenv}
out=${CARGO_TARGET_DIR:-target}

for tool in "$qemu" mformat mmd mcopy; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing $tool. Install QEMU and mtools (macOS: brew install qemu mtools) and check PATH." >&2
        exit 1
    fi
done
for file in OVMF_CODE.fd OVMF_VARS.fd; do
    if [[ ! -r "$firmware/$file" || ! -s "$firmware/$file" ]]; then
        echo "Missing or unreadable: $firmware/$file" >&2
        echo 'Run git submodule update --init mikanos-build or set OVMF_DIR to a directory containing both firmware files.' >&2
        exit 1
    fi
done

./build.sh
work=$(mktemp -d "$out/citros-esp.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT

# A fresh 32 MiB FAT volume keeps guest writes off the host filesystem.
esp=$work/esp.img
mformat -i "$esp" -C -T 65536 ::
mmd -i "$esp" ::/EFI ::/EFI/BOOT
mcopy -i "$esp" "$out/esp/EFI/BOOT/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp" "$out/esp/kernel.elf" ::/kernel.elf

monitor=(-monitor none)
if [[ -n "${QMP_SOCKET:-}" ]]; then
    monitor+=(-qmp "unix:$QMP_SOCKET,server=on,wait=off")
fi

echo 'Wait for the kernel bootinfo message, then press Ctrl+C to export the CSV.'
"$qemu" -accel tcg -m "${QEMU_MEMORY:-256M}" -nic none -no-reboot \
    -display none "${monitor[@]}" \
    -chardev "stdio,id=com1,logfile=$work/serial.log" -serial chardev:com1 \
    -drive "if=pflash,format=raw,readonly=on,file=$firmware/OVMF_CODE.fd" \
    -drive "if=pflash,format=raw,snapshot=on,file=$firmware/OVMF_VARS.fd" \
    -drive "format=raw,file=$esp"

# Do not report success (or publish an old snapshot) on a loader error or reset.
if ! grep -q '^CITROS: bootinfo ' "$work/serial.log"; then
    echo 'Kernel handoff incomplete. CSV not exported.' >&2
    exit 1
fi
# Don't replace a good export if the guest was stopped before flushing the file.
entries=$(awk -F '[ =]' '/^CITROS: memmap entries=[0-9]+ / { print $4 }' "$work/serial.log")
if [[ ! "$entries" =~ ^[1-9][0-9]*$ ]]; then
    echo 'No completed memory map on COM1. CSV not exported.' >&2
    exit 1
fi
mcopy -i "$esp" ::/memmap.csv "$work/memmap.csv"
if [[ $(awk 'END { print NR - 1 }' "$work/memmap.csv") != "$entries" ]]; then
    echo 'CSV row count differs from the UEFI descriptor count. CSV not exported.' >&2
    exit 1
fi
mv "$work/memmap.csv" "$out/memmap.csv"
echo "Saved $out/memmap.csv"
