"""Boot deliberately incomplete test volumes, never modifying target/esp/."""

import os
from pathlib import Path
import selectors
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
OVMF = Path(os.environ.get("OVMF_DIR", ROOT / "mikanos-build/devenv")).resolve()
ESP = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "esp"


def check(name, kernel, expected):
    # Use the same disk format as the launcher, not a live directory backed by
    # QEMU's virtual FAT driver. Only disposable copies are writable.
    with tempfile.TemporaryDirectory(prefix="citros-reject-", dir=ESP.parent.resolve()) as tmp:
        volume = Path(tmp) / "esp.img"
        subprocess.run(["mformat", "-i", volume, "-C", "-T", "65536", "::"], check=True)
        subprocess.run(["mmd", "-i", volume, "::/EFI", "::/EFI/BOOT"], check=True)
        efi = "EFI/BOOT/BOOTX64.EFI"
        subprocess.run(["mcopy", "-i", volume, ESP / efi, f"::/{efi}"], check=True)
        if kernel is not None:
            subprocess.run(["mcopy", "-i", volume, "-", "::/kernel.elf"], input=kernel, check=True)
        cmd = ["qemu-system-x86_64", "-accel", "tcg", "-m", "256M", "-nic", "none",
               "-display", "none", "-monitor", "none", "-serial", "stdio", "-no-reboot",
               "-drive", f"if=pflash,format=raw,readonly=on,file={OVMF}/OVMF_CODE.fd",
               "-drive", f"if=pflash,format=raw,snapshot=on,file={OVMF}/OVMF_VARS.fd",
               "-drive", f"format=raw,file={volume}"]
        log = bytearray()
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              env=dict(os.environ, TMPDIR=tmp)) as proc:
            try:
                started = time.monotonic()
                deadline = started + 240
                with selectors.DefaultSelector() as sel:
                    sel.register(proc.stdout, selectors.EVENT_READ)
                    while time.monotonic() < deadline:
                        if not sel.select(1):
                            continue
                        chunk = os.read(proc.stdout.fileno(), 4096)
                        if not chunk:
                            break
                        log.extend(chunk)
                        if b"CITROS: loader failed:" in log and log.endswith(b"\n"):
                            break
                        if b"CITROS: panic" in log or b"CITROS: kernel\r" in log:
                            break
            finally:
                proc.terminate()
                try:
                    log.extend(proc.communicate(timeout=5)[0])
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
    start = log.find(b"CITROS: loader")
    print(f"{name} ({time.monotonic() - started:.1f}s):", log[max(0, start):].decode(errors="replace"), flush=True)
    assert proc.returncode == 0, proc.returncode
    assert expected in log and b"CITROS: loader failed:" in log
    assert not any(text in log for text in (b"CITROS: ELF [", b"CITROS: kernel\r", b"CITROS: panic"))


if __name__ == "__main__":
    image = bytearray((ESP / "kernel.elf").read_bytes())
    check("missing", None, b"read failed: NOT_FOUND")
    check("truncated", image[:32], b"rejected: Truncated")
    phoff = struct.unpack_from("<Q", image, 32)[0]
    assert struct.unpack_from("<I", image, phoff)[0] == 1
    bad_size = image.copy()
    struct.pack_into("<Q", bad_size, phoff + 40, 0)
    check("filesz > memsz", bad_size, b"rejected: FileLargerThanMemory")
    offset = struct.unpack_from("<Q", image, phoff + 8)[0]
    struct.pack_into("<Q", image, phoff + 8, offset + 1)
    struct.pack_into("<Q", image, phoff + 48, 1)
    check("page mismatch, align=1", image, b"rejected: InvalidLayout")
