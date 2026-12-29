# CitrOS

[日本語](READMEjp.md) · [Roadmap](https://github.com/smirror/citros/issues/32)

CitrOS is an educational OS written in Rust, inspired by [MikanOS](https://github.com/uchan-nos/mikanos). The goal is to run Monkey applications on real hardware. In QEMU, the x86_64 UEFI loader now places `kernel.elf` in memory, exits Boot Services and transfers control to a separate bare-metal Rust kernel.

## Boot in QEMU

Install Git, Bash, [rustup](https://rustup.rs/), `qemu-system-x86_64` and mtools (Homebrew: `brew install qemu mtools`; Ubuntu: `sudo apt install qemu-system-x86 mtools`). QEMU uses software emulation (TCG), including on Apple Silicon.

```sh
git clone https://github.com/smirror/citros.git
cd citros
git submodule update --init mikanos-build
rustup toolchain install stable --profile minimal --component rustfmt,clippy
rustup target add --toolchain stable x86_64-unknown-uefi x86_64-unknown-none
./qemu_run.sh
```

The script builds both binaries and boots the loader without a graphical window. Wait for **`no supported xhci; idle`** after `CITROS: bootinfo` on the terminal (COM1), then press **Ctrl+C** to stop QEMU and export `target/memmap.csv`. Counts may vary:

```text
CITROS: loader
CITROS: memmap entries=50 descriptor_size=48
CITROS: ELF [0x100000,0x10f000) entry=0x100000
CITROS: GOP 800x600 stride=800 Bgr
CITROS: exited 800x600 entries=53 stride=48 stack=[0xe83e000,0xe84e000)
CITROS: kernel
CITROS: bootinfo 800x600 entries=53 stride=48 map=0xe84e000
```

The [loader](src/main.rs) attempts a new CSV snapshot, loads the ELF and draws red, green and blue bars via GOP. `exited` is logged only after `ExitBootServices` succeeds. The [kernel](kernel/src/main.rs) prints the last two lines of this excerpt, installs its interrupt table and scans PCI. With no xHCI controller it halts without returning to OVMF. The launcher checks CSV rows against the earlier `memmap` count before replacing the last export. If you set `CARGO_TARGET_DIR`, look for `memmap.csv` there instead.

### USB mouse and exception tests

Use `QEMU_USB=xhci ./qemu_run.sh` for the controller alone or `QEMU_USB=mouse ./qemu_run.sh` for a virtual USB mouse. Add `QEMU_WINDOW=1` for a window if supported. No host USB passthrough is needed.

```bash
./build.sh
python3 tests/qemu_input.py --evidence target/input-check
```

The headless test boots dedicated fault and polling builds outside the normal ESP. Compare live QMP inputs, reports, screenshots and CPU state in `poll/` and `irq/`. [Design and verification notes (Japanese)](docs/usb-mouse.md).

### Compare memory maps

`QEMU_MEMORY=512M ./qemu_run.sh` changes the emulated RAM from the default 256 MiB. Run these checks from the repository root with Python 3 (standard library only):

```sh
# Boot at both RAM sizes and capture the guest screen, logs, registers and CSV.
python3 tests/qemu_memmap.py --evidence target/boot-check
# Test missing, truncated, size-inconsistent and page-misaligned kernels.
./build.sh
python3 tests/qemu_reject.py --evidence target/boot-check

# Boot the same FAT twice, then test write protection and a full volume.
python3 tests/qemu_media.py --evidence target/boot-check
```

An existing CSV, a read-only disk or a full volume produces `CITROS: CSV skipped:` without blocking boot or replacing a previous host export. See `target/boot-check/gop-256.png` for the loader's RGB bars and the kernel's `Hello, CitrOS!`, resolution, final map metrics and `Kernel ready` after scrolling. [Console and CI design (Japanese)](docs/console-and-boot.md). The test compares the resolution, final descriptor count and stride in `exited` and `bootinfo`, verifies a halted CPU in kernel code on its own stack, and checks the increase in conventional memory.

The CSV contains the numeric UEFI type, physical start address, number of 4 KiB pages and attribute bits. Type 7 is `EfiConventionalMemory`. This snapshot is for inspection only: allocations and file I/O can invalidate its map key. Obtain a new map before `ExitBootServices`. See the [design notes (Japanese)](docs/memory-map.md).

### What the launcher uses

- [build.sh](build.sh) builds two `no_std` binaries sharing [citros-boot](boot-info/src/lib.rs). The [loader](src/main.rs) uses the `uefi` crate. The [kernel](kernel/src/main.rs) has no UEFI dependency and defines `KernelMain` with the System V AMD64 ABI.
- [qemu_run.sh](qemu_run.sh) uses mtools to put the PE32+ loader at `/EFI/BOOT/BOOTX64.EFI` and the static ELF64 kernel at `/kernel.elf` on the same fresh FAT image (ESP). No root privileges, disk mounts or loop devices are needed to boot.
- The pinned `mikanos-build` submodule supplies OVMF. If firmware files are missing, run `git submodule update --init mikanos-build` or use `OVMF_DIR=/path/to/firmware ./qemu_run.sh` with a matching `OVMF_CODE.fd` and `OVMF_VARS.fd` pair. QEMU reads the code as read-only and discards variable changes on exit. The launcher removes the temporary disk image after exporting the CSV.

## Build and check without QEMU

```sh
cargo +stable fmt --all -- --check
cargo +stable test --locked --workspace
cargo +stable clippy --locked -p citros --target x86_64-unknown-uefi --all-features -- -D warnings
cargo +stable clippy --locked -p citros-kernel --target x86_64-unknown-none --all-features -- -D warnings
./build.sh
python3 tests/boot_artifacts.py
```

The staged files are under `target/esp/` (or `$CARGO_TARGET_DIR/esp/`). The test checks the EFI application format and that the kernel entry at `0x100000` points to executable bytes in a `PT_LOAD` segment. See [the linker script](kernel/kernel.ld) and [design notes (Japanese)](docs/kernel-elf.md). Building alone does not test firmware startup.

## Contributing

Contributions and design discussions are welcome. See the [roadmap](https://github.com/smirror/citros/issues/32) for upcoming work on memory management, graphics, drivers, tasks and filesystems.

## License

See [LICENSE](LICENSE).
