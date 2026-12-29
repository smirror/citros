#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

out=${CARGO_TARGET_DIR:-target}
loader=x86_64-unknown-uefi
kernel=x86_64-unknown-none

cargo +stable build --locked --release -p citros --target "$loader"
cargo +stable build --locked --release -p citros-kernel --target "$kernel"

# Stage just the boot files. Only the loader is executable by UEFI.
mkdir -p "$out/esp/EFI/BOOT"
cp "$out/$loader/release/citros.efi" "$out/esp/EFI/BOOT/BOOTX64.EFI"
cp "$out/$kernel/release/citros-kernel" "$out/esp/kernel.elf"
