# CLAUDE.md

CitrOS is an educational x86_64 OS in Rust, inspired by MikanOS. A UEFI loader (`src/`) places a separate bare-metal kernel (`kernel/`) in memory, exits Boot Services and hands over `BootInfo` (`boot-info/`).

This file is an index. Open only the documents the task needs.

## Read on demand

| Task | Start here |
| --- | --- |
| Setup, running in QEMU, test commands | `README.md` |
| ELF loading and handoff | `docs/kernel-elf.md` |
| Memory map, page tables, heap | `docs/memory-map.md`, `docs/memory-and-boot.md` |
| Console and boot checks | `docs/console-and-boot.md`, `docs/boot-verification.md` |
| Layers and windows | `docs/layers.md` |
| USB mouse and keyboard | `docs/usb-mouse.md`, `docs/keyboard.md` |
| Exact CI steps | `.github/workflows/rust.yml` |

## Invariants

- The loader may use the `uefi` crate. The kernel has no UEFI dependency. Share types between them only through `boot-info`.
- Give each `unsafe` block a `SAFETY` comment that states why it holds.
- Interrupt handlers do not draw. Code that processes the reports updates the screen.
- `mikanos-build/` is a pinned submodule that supplies the firmware. Do not edit it.

## Verify

Use `cargo +stable`, as CI does.

```sh
cargo +stable fmt --all -- --check
cargo +stable test --locked --workspace
cargo +stable clippy --locked -p citros --target x86_64-unknown-uefi --all-features -- -D warnings
cargo +stable clippy --locked -p citros-kernel --target x86_64-unknown-none --all-features -- -D warnings
./build.sh && python3 tests/boot_artifacts.py
```

Then run the `tests/qemu_*.py` script that covers the change. A build does not show that the system boots, and QEMU does not show that real hardware works. Say which one you checked.
