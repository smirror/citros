"""Boot twice, checking the kernel handoff separately from the earlier CSV."""

import argparse
import csv
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import tempfile
import time

from boot_artifacts import check_kernel
from qemu_capture import capture
from memory_checks import check_memory

ROOT = Path(__file__).resolve().parents[1]
SNAPSHOT = re.compile(rb"CITROS: memmap entries=(\d+) descriptor_size=(\d+)\r?\n")
PLACED = re.compile(rb"CITROS: ELF \[(0x[\da-f]+),(0x[\da-f]+)\) entry=(0x[\da-f]+)")
METRICS = rb"(\d+)x(\d+) entries=(\d+) stride=(\d+)"
EXITED = re.compile(rb"CITROS: exited " + METRICS + rb" stack=\[(0x[\da-f]+),(0x[\da-f]+)\)")
READY = re.compile(rb"CITROS: kernel\r?\nCITROS: bootinfo " + METRICS + rb" map=(0x[\da-f]+)\r?\n")


def boot(out, mib, evidence, timeout=240):
    sock = out / f"qmp-{mib}"
    env = dict(os.environ, CARGO_TARGET_DIR=str(out), QEMU_MEMORY=f"{mib}M", QMP_SOCKET=str(sock),
               QEMU_USB='none', QEMU_WINDOW='0')
    with subprocess.Popen(
        ["./qemu_run.sh"], cwd=ROOT, env=env, start_new_session=True,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as proc:
        log = bytearray()
        try:
            # Includes a cold cross-build and software CPU emulation on arm64.
            deadline = time.monotonic() + timeout
            with selectors.DefaultSelector() as sel:
                sel.register(proc.stdout, selectors.EVENT_READ)
                while time.monotonic() < deadline:
                    if not sel.select(1):
                        continue
                    chunk = os.read(proc.stdout.fileno(), 4096)
                    if not chunk:
                        break
                    log.extend(chunk)
                    if any(marker in log for marker in (b'CITROS: no supported xhci; idle',
                                                        b'panic', b'failed:', b'CITROS: exception')):
                        break
                else:
                    raise TimeoutError(f"{mib} MiB: kernel did not start within {timeout}s")
            ready = READY.search(log)
            if ready:
                # Leave QEMU running after the marker. A reset exits -no-reboot.
                time.sleep(1)
                assert proc.poll() is None, "guest exited before Ctrl+C"
                screen = (evidence or out) / f"gop-{mib}.png"
                registers = evidence / f"registers-{mib}.txt" if evidence else None
                text = log.decode(errors='replace')
                regs = capture(sock, screen, registers, *map(int, ready.groups()[:4]), text)
                counts = check_memory(text, regs)
                print(f'{mib} MiB: candidate/reserved/unreported pages: {counts}')
        finally:
            # Same exit path as Ctrl+C in the terminal, including CSV extraction.
            try:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGINT)
                log.extend(proc.communicate(timeout=10)[0])
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                log.extend(proc.communicate()[0])
                raise
            finally:
                # Also retain the partial output on timeout or a failed QMP check.
                if evidence:
                    (evidence / f"boot-{mib}.log").write_bytes(log)
    if proc.returncode or not ready or log.count(b"CITROS: loader\r\n") != 1:
        raise RuntimeError(log.decode(errors="replace"))
    exited = EXITED.search(log, 0, ready.start())
    assert exited and exited.groups()[:4] == ready.groups()[:4]
    assert int(ready[3]) > 0 and int(ready[4]) >= 40
    stack = range(int(exited[5], 16), int(exited[6], 16))
    assert len(stack) == 64 * 1024 and int(ready[5], 16) == stack.stop
    expected, executable = check_kernel((out / "esp/kernel.elf").read_bytes())
    placed = PLACED.search(log, 0, exited.start())
    assert placed and tuple(int(n, 16) for n in placed.groups()) == expected
    rip = int(re.search(r"RIP=([\da-fA-F]+)", regs)[1], 16)
    rsp = int(re.search(r"RSP=([\da-fA-F]+)", regs)[1], 16)
    assert b'CITROS: no supported xhci; idle' in log and b'CITROS: exception' not in log
    assert not int(re.search(r'RFL=([\da-fA-F]+)', regs)[1], 16) & 0x200
    assert "HLT=1" in regs and any(rip in code for code in executable), regs
    assert rsp in stack, regs
    print(f"RIP={rip:#x} halted in kernel, RSP={rsp:#x} in dedicated stack")
    assert log.count(b"CITROS: kernel\r\n") == 1 and b"panic" not in log
    assert b"CITROS: GOP " + ready[1] + b"x" + ready[2] in log[:exited.start()]
    print(ready[0].decode().strip())
    snapshot = SNAPSHOT.search(log, 0, exited.start())
    assert snapshot
    count, stride = map(int, snapshot.groups())
    if evidence:
        (evidence / f"memmap-{mib}.csv").write_bytes((out / "memmap.csv").read_bytes())
    with (out / "memmap.csv").open(newline="") as source:
        reader = csv.reader(source)
        assert next(reader) == ["type", "physical_start", "pages", "attributes"]
        rows = list(reader)
    assert len(rows) == count > 0 and stride >= 40
    conventional = 0
    for kind, start, pages, attributes in rows:
        assert int(start, 16) % 4096 == 0 and int(pages) > 0
        assert 0 <= int(attributes, 16) < 2**64
        if int(kind) == 7:  # EfiConventionalMemory
            conventional += int(pages)
    print(f"{mib} MiB: {count} entries, {stride} bytes each, {conventional} conventional pages")
    return conventional, counts[0]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", type=Path, help="retain serial logs, registers and screenshot")
    evidence = parser.parse_args().evidence
    if evidence:
        evidence.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="citros-") as tmp:
        out = Path(tmp).resolve()
        small = boot(out, 256, evidence)
        large = boot(out, 512, evidence)
        assert all(0 < a < b for a, b in zip(small, large)), (small, large)
