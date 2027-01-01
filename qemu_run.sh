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

# Explicitly select MSI (not MSI-X) on the emulated controller. No host USB.
# Keep the default fully headless; opt into the emulator's window if available.
devices=(-nic none)
case ${QEMU_USB:-none} in
    none) ;;
    xhci|mouse|keyboard)
        devices+=(-device qemu-xhci,id=xhci,msi=on,msix=off)
        if [[ $QEMU_USB != xhci ]]; then
            devices+=(-device usb-mouse,id=mouse,bus=xhci.0)
        fi
        if [[ $QEMU_USB == keyboard ]]; then
            devices+=(-device usb-kbd,id=kbd,bus=xhci.0)
        fi ;;
    *) echo 'QEMU_USB must be none, xhci, mouse or keyboard' >&2; exit 1 ;;
esac
if [[ ${QEMU_WINDOW:-0} != 1 ]]; then
    devices+=(-display none)
fi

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

echo 'Wait for idle or mouse ready after bootinfo, then press Ctrl+C to export the CSV.'
"$qemu" -accel tcg -m "${QEMU_MEMORY:-256M}" -no-reboot \
    "${devices[@]}" "${monitor[@]}" \
    -chardev "stdio,id=com1,logfile=$work/serial.log" -serial chardev:com1 \
    -drive "if=pflash,format=raw,readonly=on,file=$firmware/OVMF_CODE.fd" \
    -drive "if=pflash,format=raw,snapshot=on,file=$firmware/OVMF_VARS.fd" \
    -drive "format=raw,file=$esp"

bash scripts/finish_boot.sh "$work" "$out"
