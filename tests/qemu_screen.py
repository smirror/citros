"""Boot the same ESP pair twice and derive each panel from that guest's RAM."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import time

from boot_artifacts import check_kernel
from memory_checks import check_memory, read_handoff
from qemu_capture import check_colors, check_console, panel_lines, physical_reader, read_console, save_screen
from qemu_input import launch
from qemu_volume import ESP


def wait_for_kernel(guest, executable, timeout=90):
    # Firmware may also halt. Neither RGB stripes nor serial events prove that
    # the kernel has finished drawing. Do not read a serial file here.
    deadline = time.monotonic() + timeout
    regs = ''
    while time.monotonic() < deadline:
        regs = guest.monitor('info registers')
        ip = re.search(r'RIP=([a-fA-F0-9]+)', regs)
        if ip and 'HLT=1' in regs and any(int(ip[1], 16) in r for r in executable):
            break
        time.sleep(0.2)
    else:
        raise TimeoutError(f'no halted kernel in {guest.directory}: {regs}')
    (guest.directory / 'idle.regs').write_text(regs)
    assert guest.qmp('query-status')['running']
    assert not int(re.search(r'RFL=([a-fA-F0-9]+)', regs)[1], 16) & 0x200
    return regs


def expected_panel(snapshot):
    _, _, width, height, pitch, fmt = snapshot['framebuffer']
    _, size, stride, _ = snapshot['map']
    runs = ''.join(label[0].upper() for label, _, _ in snapshot['runs'])
    return panel_lines(width, height, ('Rgb', 'Bgr')[fmt], pitch, size // stride,
                       stride, runs, snapshot['counts'])


def verify_panel(actual, snapshot):
    expected = expected_panel(snapshot)
    assert actual == expected, (actual, expected)


def screen(guest, kernel_region, executable):
    regs = wait_for_kernel(guest, executable)
    ppm = guest.serial.parent / 'screen.ppm'  # disposable QEMU directory
    snapshot = read_handoff(regs, physical_reader(guest.qmp, ppm.with_suffix('.bin')))
    assert tuple(snapshot['kernel']) == kernel_region[:2]
    width, height = snapshot['framebuffer'][2:4]
    guest.qmp('screendump', filename=str(ppm))
    image = save_screen(ppm, guest.directory / 'screen.png', width, height)
    check_colors(image, width, height)
    actual = read_console(image, width, height)
    # Preserve both sides before asserting: no raw dumps or screen-derived
    # expectations. A failed comparison is reproducible from this JSON alone.
    result = dict(snapshot, expected=expected_panel(snapshot), actual=actual)
    (guest.directory / 'panel.json').write_text(json.dumps(result, indent=2))
    verify_panel(actual, snapshot)
    print(f'{guest.directory.name}: all 10 rows match QMP handoff, '
          f'{len(snapshot["descriptors"])} descriptors, {len(snapshot["runs"])} runs, '
          f'C/R/U={snapshot["counts"]}')
    return image, regs, snapshot


def pair_hashes():
    return {f'esp/{name}': sha256((ESP / name).read_bytes()).hexdigest()
            for name in ('EFI/BOOT/BOOTX64.EFI', 'kernel.elf')}


def run(out):
    manifest = json.loads((ESP.parent / 'manifest.json').read_text())
    assert pair_hashes() == manifest['sha256']
    kernel = (ESP / 'kernel.elf').read_bytes()
    region, executable = check_kernel(kernel)
    with launch(out / 'com1', kernel) as guest:
        guest.wait('CITROS: no supported xhci; idle')
        log = guest.serial.read_text(errors='replace')
        assert log.count('CITROS: loader\n') == 1 and 'exception' not in log and 'panic' not in log
        image, regs, before = screen(guest, region, executable)
        # Keep the original loader and kernel log checks in addition to RAM.
        dimensions = tuple(map(int, re.search(
            r'CITROS: exited (\d+)x(\d+) entries=(\d+) stride=(\d+)', log).groups()))
        check_console(image, *dimensions, log)
        check_memory(log, regs)
        root = int(re.search(r'CR3=([0-9a-fA-F]+)', regs)[1], 16)
    assert pair_hashes() == manifest['sha256']
    with launch(out / 'none', kernel, serial=False) as guest:
        _, regs, after = screen(guest, region, executable)
        # UART-dependent allocations may change the counts, not the display
        # mode, descriptor stride or overall physical span on this machine.
        assert before['framebuffer'][2:] == after['framebuffer'][2:]
        assert before['map'][2:] == after['map'][2:]
        assert all(after['counts']) and sum(before['counts']) == sum(after['counts'])
        assert int(re.search(r'CR3=([0-9a-fA-F]+)', regs)[1], 16) == root
    assert pair_hashes() == manifest['sha256']
    print('Same boot pair and verified RGB/text panels with -serial none:', manifest['sha256'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence', type=Path, required=True)
    run(parser.parse_args().evidence)
