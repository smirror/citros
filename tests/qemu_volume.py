"""Disposable FAT fixtures for boots that cannot use the launcher's fresh ESP."""

from contextlib import contextmanager
import os
from pathlib import Path
import selectors
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
OVMF = Path(os.environ.get('OVMF_DIR', ROOT / 'mikanos-build/devenv')).resolve()
ESP = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')).resolve() / 'esp'


@contextmanager
def disk(kernel):
    with tempfile.TemporaryDirectory(prefix='citros-volume-', dir=ESP.parent) as tmp:
        volume = Path(tmp) / 'esp.img'
        subprocess.run(['mformat', '-i', volume, '-C', '-T', '65536', '::'], check=True)
        subprocess.run(['mmd', '-i', volume, '::/EFI', '::/EFI/BOOT'], check=True)
        efi = 'EFI/BOOT/BOOTX64.EFI'
        subprocess.run(['mcopy', '-i', volume, ESP / efi, f'::/{efi}'], check=True)
        if kernel is not None:
            subprocess.run(['mcopy', '-i', volume, '-', '::/kernel.elf'], input=kernel, check=True)
        yield volume


def boot(volume, name, evidence, *, readonly=False, reject=False):
    work = volume.parent
    out = work / name
    out.mkdir()
    # IDE rejects a read-only hard disk. OVMF also supports virtio-blk.
    mode = 'if=none,id=esp,readonly=on,' if readonly else ''
    cmd = ['qemu-system-x86_64', '-accel', 'tcg', '-m', '256M', '-nic', 'none',
           '-display', 'none', '-monitor', 'none', '-serial', 'stdio', '-no-reboot',
           '-drive', f'if=pflash,format=raw,readonly=on,file={OVMF}/OVMF_CODE.fd',
           '-drive', f'if=pflash,format=raw,snapshot=on,file={OVMF}/OVMF_VARS.fd',
           '-drive', f'{mode}format=raw,file={volume}']
    if readonly:
        # Without an explicit boot index this OVMF can prefer its internal shell.
        cmd += ['-device', 'virtio-blk-pci,drive=esp,bootindex=1']
    log = bytearray()
    started = time.monotonic()
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          env=dict(os.environ, TMPDIR=str(work))) as proc:
        try:
            with selectors.DefaultSelector() as sel:
                sel.register(proc.stdout, selectors.EVENT_READ)
                while time.monotonic() - started < 120:
                    if not sel.select(1):
                        continue
                    chunk = os.read(proc.stdout.fileno(), 4096)
                    if not chunk:
                        raise RuntimeError(f'{name}: premature QEMU exit')
                    log.extend(chunk)
                    if any(marker in log for marker in (b'CITROS: panic', b'CITROS: kernel panic',
                                                        b'CITROS: exit failed:', b'CITROS: exception')):
                        raise RuntimeError(f'{name}: guest failure')
                    if log.endswith(b'\n') and (b'CITROS: loader failed:' in log or
                                                 b'CITROS: no supported xhci; idle' in log):
                        break
                else:
                    raise TimeoutError(name)
        finally:
            proc.terminate()
            try:
                log.extend(proc.communicate(timeout=5)[0])
            except subprocess.TimeoutExpired:
                proc.kill()
                log.extend(proc.communicate()[0])
                raise
            finally:
                if evidence:
                    evidence.mkdir(parents=True, exist_ok=True)
                    (evidence / f'{name}.log').write_bytes(log)
                print(f'{name} ({time.monotonic() - started:.1f}s):',
                      log[max(0, log.find(b'CITROS: loader')):].decode(errors='replace'), flush=True)
    assert proc.returncode == 0, proc.returncode
    (work / 'serial.log').write_bytes(log)
    # Run exactly the launcher's verdict and export path for every fixture.
    result = subprocess.run(['bash', ROOT / 'scripts/finish_boot.sh', work, out])
    assert result.returncode == (1 if reject else 0), (name, result.returncode)
    print(f'{name}: normal boot verdict = {result.returncode}')
    return log, out / 'memmap.csv'
