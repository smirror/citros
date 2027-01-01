"""Live QEMU device tests. Run ./build.sh first. No host USB passthrough."""

import argparse
from contextlib import contextmanager
from hashlib import sha256
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import time
import json

from qemu_capture import command, check_desktop, save_screen
from memory_checks import check_memory
from qemu_volume import ROOT, ESP, OVMF, disk


def variant(feature):
    # Never stage probe builds in the normal ESP.
    with tempfile.TemporaryDirectory(prefix='citros-variant-') as tmp:
        target = 'x86_64-unknown-none'
        # Match boot_bundle.py: a different ELF size can change the displayed page counts.
        env = dict(os.environ, CARGO_TARGET_DIR=tmp)
        for key in list(env):
            if key == 'RUSTFLAGS' or (key.startswith('CARGO_') and key.endswith('_RUSTFLAGS')):
                del env[key]
        env.pop('CARGO_BUILD_BUILD_DIR', None)
        subprocess.run(['cargo', '+stable', 'build', '--locked', '--release', '-p',
                        'citros-kernel', '--target', target, '--target-dir', tmp,
                        '--features', feature], cwd=ROOT, env=env, check=True)
        return (Path(tmp) / target / 'release/citros-kernel').read_bytes()


class Guest:
    def __init__(self, process, stream, directory, serial):
        self.process = process
        self.stream = stream
        self.directory = directory
        self.serial = serial

    def wait(self, pattern, timeout=90):
        log = ''
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            log = self.serial.read_text(errors='replace') if self.serial.exists() else ''
            match = re.search(pattern, log)
            if match:
                return match
            if self.process.poll() is not None or any(x in log for x in
                    ['panic', 'fatal stop', 'failed:', 'UEFI Interactive Shell']):
                break
            time.sleep(0.05)
        raise AssertionError(f'No {pattern} in {self.directory.name}/{self.serial.name}: {log[-480:]}')

    def qmp(self, name, **args):
        return command(self.stream, name, **args)

    def monitor(self, line):
        return self.qmp('human-monitor-command', **{'command-line': line})

    def registers(self, label, halted, interruptible=False):
        time.sleep(0.25)
        assert self.qmp('query-status')['running']
        regs = self.monitor('info registers')
        (self.directory / f'{label}.regs').write_text(regs)
        assert f'HLT={int(halted)}' in regs, regs
        flags = int(re.search(r'RFL=([0-9a-fA-F]+)', regs)[1], 16)
        assert bool(flags & 0x200) == interruptible, regs
        if interruptible:
            # The halted RIP points just past HLT in the actual guest. Verify
            # that STI and HLT are adjacent and CLI follows, not a fatal halt.
            ip = int(re.search(r'RIP=([0-9a-fA-F]+)', regs)[1], 16)
            code = self.monitor(f'x /3bx {ip-2:#x}')
            (self.directory / f'{label}.wait').write_text(code)
            assert re.findall(r'0x[0-9a-f]{2}\b', code.lower())[-3:] == ['0xfb', '0xf4', '0xfa'], code
        assert self.serial.read_bytes().count(b'CITROS: loader\r\n') == 1
        return regs


@contextmanager
def launch(directory, image, devices=(), *, serial=True):
    directory = directory.resolve()
    directory.mkdir(exist_ok=True, parents=True)
    (directory / 'launch.json').write_text(json.dumps({
        'devices': devices, 'serial': 'file:serial.log' if serial else 'none',
        'kernel_sha256': sha256(image).hexdigest(),
        'loader_sha256': sha256((ESP / 'EFI/BOOT/BOOTX64.EFI').read_bytes()).hexdigest(),
    }, indent=2))
    with disk(image) as volume, (directory / 'qemu.log').open('wb') as output:
        work = volume.parent
        cmd = ['qemu-system-x86_64', '-accel', 'tcg', '-m', '256M', '-nic', 'none',
               '-display', 'none', '-no-reboot', '-monitor', 'none',
               '-serial', 'file:serial.log' if serial else 'none',
               '-qmp', 'unix:qmp,server=on,wait=off',
               '-drive', f'if=pflash,format=raw,readonly=on,file={OVMF}/OVMF_CODE.fd',
               '-drive', f'if=pflash,format=raw,snapshot=on,file={OVMF}/OVMF_VARS.fd',
               '-drive', 'format=raw,file=esp.img', *devices]
        with subprocess.Popen(cmd, cwd=work, env=dict(os.environ, TMPDIR=str(work)),
                              stdout=output, stderr=subprocess.STDOUT) as proc:
            try:
                with socket.socket(socket.AF_UNIX) as client:
                    client.settimeout(10)
                    deadline = time.monotonic() + 10
                    while True:
                        try:
                            client.connect(str(work / 'qmp'))
                            break
                        except (FileNotFoundError, ConnectionRefusedError):
                            if proc.poll() is not None or time.monotonic() > deadline:
                                raise
                            time.sleep(0.05)
                    with client.makefile('rwb', buffering=0) as stream:
                        assert 'QMP' in json.loads(stream.readline())
                        command(stream, 'qmp_capabilities')
                        yield Guest(proc, stream, directory, work / 'serial.log')
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise
                finally:
                    if not serial:
                        assert not (work / 'serial.log').exists()
                    if (work / 'serial.log').exists():
                        log = (work / 'serial.log').read_bytes()
                        (directory / 'serial.log').write_bytes(log)
                        print(directory.name, log[log.find(b'CITROS: kernel\r'):][-280:].decode(errors='replace'))


def exceptions(out, normal):
    assert b'CITROS: heap-probe' not in normal
    with launch(out / 'normal', normal) as guest:
        guest.wait('CITROS: no supported xhci; idle')
        assert not any(d['qdev_id'] == 'xhci' for b in guest.qmp('query-pci') for d in b['devices'])
        regs = guest.registers('normal', True)
        log = guest.serial.read_text(errors='replace')
        check_memory(log, regs)
        assert 'exception' not in log and 'panic' not in log
    probe = variant('heap-probe')
    assert probe != normal and b'CITROS: heap-probe' in probe
    with launch(out / 'heap-probe', probe) as guest:
        guest.wait('CITROS: no supported xhci; idle')
        regs = guest.registers('recovered', True)
        log = guest.serial.read_text(errors='replace')
        check_memory(log, regs, heap_probe=True)
        assert 'exception' not in log and 'panic' not in log
    with launch(out / 'fault', variant('fault-probe')) as guest:
        guest.wait(r'exception BP vector=3 rip=0x[0-9a-f]+ error=0x0\n'
                   r'CITROS: breakpoint resumed\nCITROS: exception UD vector=6 rip=0x[0-9a-f]+ '
                   r'error=0x0\nCITROS: fatal stop\n')
        regs = guest.registers('fatal', True)
        log = guest.serial.read_text(errors='replace')
        lo, hi = (int(v, 16) for v in re.search(r'ELF \[(0x[0-9a-f]+),(0x[0-9a-f]+)\)', log).groups())
        for table, limit in [('GDT', 23), ('IDT', 4095)]:
            base, last = (int(v, 16) for v in re.search(rf'{table}=\s*([0-9a-f]+) ([0-9a-f]+)', regs).groups())
            assert last == limit and lo <= base <= base + last < hi
        # INT3 saves the following instruction, UD2 saves the faulting one.
        bp, ud = (int(v, 16) for v in re.findall(r'vector=\d+ rip=(0x[0-9a-f]+)', log))
        assert lo <= bp-1 < hi and lo <= ud < hi
        opcodes = guest.monitor(f'x /1bx {bp-1:#x}') + guest.monitor(f'x /2bx {ud:#x}')
        (guest.directory / 'fault-opcodes.txt').write_text(opcodes)
        assert re.findall(r'0x[0-9a-f]{2}\b', opcodes.lower()) == ['0xcc', '0x0f', '0x0b']
    with launch(out / 'page-fault', variant('page-probe')) as guest:
        fault = guest.wait(r'CITROS: cr2=0xffff800000000000\n'
                           r'CITROS: exception PF vector=14 rip=(0x[0-9a-f]+) error=0x0\n'
                           r'CITROS: fatal stop\n')
        regs = guest.registers('fatal', True)
        check_memory(guest.serial.read_text(errors='replace'), regs)
        assert int(re.search(r'CR2=([0-9a-fA-F]+)', regs)[1], 16) == 0xffff800000000000
        code = guest.monitor(f'x /3bx {fault[1]}')
        (guest.directory / 'fault-opcodes.txt').write_text(code)
        assert re.findall(r'0x[0-9a-f]{2}\b', code.lower()) == ['0x48', '0x8b', '0x00'], code


XHCI = ['-device', 'qemu-xhci,id=xhci,msi=on,msix=off']
MOUSE = XHCI + ['-device', 'usb-mouse,id=mouse,bus=xhci.0']


def check_pci(guest):
    match = guest.wait(r'CITROS: xhci (\d+):(\d+)\.(\d+) bar=(0x[0-9a-f]+)\n')
    buses = guest.qmp('query-pci')
    (guest.directory / 'pci.json').write_text(json.dumps(buses, indent=2))
    device, = [d for b in buses for d in b['devices'] if d['qdev_id'] == 'xhci']
    bdf = tuple(int(x) for x in match.groups()[:3])
    assert bdf == (device['bus'], device['slot'], device['function'])
    bar, = [r for r in device['regions'] if r['bar'] == 0]
    assert int(match[4], 16) == bar['address'] and bar['type'] == 'memory'
    assert device['class_info']['class'] == 0x0c03
    vendor, dev = device['id']['vendor'], device['id']['device']
    assert f'pci {bdf[0]}:{bdf[1]}.{bdf[2]} {vendor:04x}:{dev:04x} class=0c0330' in guest.serial.read_text(errors='replace')
    print(f'QMP matched xHCI {bdf} {vendor:04x}:{dev:04x} BAR0={bar["address"]:#x}')
    guest.wait('CITROS: xhci noop=65 code=1')
    log = guest.serial.read_text(errors='replace')
    ranges = {k: tuple(int(s, 16) for s in (a, b)) for k, a, b in
              re.findall(r'(ELF |dma |handoff=|fb=|stack=)\[(0x\w+),(0x\w+)\)', log)}
    lo, hi = ranges['dma ']
    assert ranges['ELF '][0] <= lo < hi <= ranges['ELF '][1] <= 2**32
    assert lo % 4096 == 0 and hi - lo == 16384
    for key in ('stack=', 'handoff=', 'fb='):
        a, b = ranges[key]
        assert hi <= a or b <= lo, ranges
        if key in ('handoff=', 'fb='):
            assert f'CITROS: protect [{a:#x},{b:#x})' in log


def snapshot(guest, label, screen, x, y, pressed):
    width, height, _, _ = screen
    ppm = guest.serial.with_suffix('.ppm')
    guest.qmp('screendump', filename=str(ppm))
    image = save_screen(ppm, guest.directory / f'{label}.png', width, height)
    tip = 3 * (y * width + x)
    fill = tip + 3 * (4 * width + 2)
    assert image[tip:tip+3] == bytes(3)
    assert image[fill:fill+3] == (bytes([255,184,0]) if pressed else b'\xff'*3)
    return image


def replace_box(image, reference, width, x, y):
    result = bytearray(image)
    for i in range(16):
        start = 3 * ((y+i)*width + x)
        result[start:start+36] = reference[start:start+36]
    return result


ARROW = (
    '#           ',
    '##          ',
    '#.#         ',
    '#..#        ',
    '#...#       ',
    '#....#      ',
    '#.....#     ',
    '#......#    ',
    '#.......#   ',
    '#........#  ',
    '#.....##### ',
    '#..##.#     ',
    '#.# #..#    ',
    '##   #..#   ',
    '#    #..#   ',
    '      ##    ',
)


def check_cursor(image, background, width, x, y, pressed, label):
    assert 0 <= x <= width - len(ARROW[0]) and 0 <= y <= len(image) // (3 * width) - len(ARROW)
    colors = {'#': bytes(3), '.': bytes((255, 184, 0)) if pressed else b'\xff'*3}
    covered = set()
    for dy, row in enumerate(ARROW):
        for dx, part in enumerate(row):
            i = 3 * ((y + dy) * width + x + dx)
            under = bytes(background[i:i+3])
            assert image[i:i+3] == colors.get(part, under), (label, dx, dy)
            if part != ' ':
                covered.add(under)
    return covered


def exercise(guest, mode):
    check_pci(guest)
    screen = tuple(map(int, guest.wait(r'bootinfo (\d+)x(\d+) entries=(\d+) stride=(\d+)').groups()))
    ready = guest.wait(rf'mouse ready {mode} x=(\d+) y=(\d+)\n')
    x, y = origin = tuple(map(int, ready.groups()))
    hid = re.search(r'Mouse #(\d+): QEMU HID Mouse', guest.monitor('info mice'))
    assert hid, 'no QEMU HID mouse'
    guest.monitor('mouse_set ' + hid[1])
    assert '* Mouse #' + hid[1] in guest.monitor('info mice')
    regs = guest.registers('initial', mode == 'irq', interruptible=mode == 'irq')
    log = guest.serial.read_text(errors='replace')
    check_memory(log, regs)
    initial = snapshot(guest, 'initial', screen, x, y, False)
    # Move off the text, then across the background. Cross the transfer-ring link.
    inputs = [('y', 90), ('y', 100), ('x', 63), ('x', -39), ('left', True), ('left', False)]
    inputs += [('y', -100), ('y', -18)] + [('x', step) for _ in range(5) for step in (4, -4)]
    events = []
    trace = []
    for n, (axis, value) in enumerate(inputs, 1):
        if axis == 'left':
            event = {'type': 'btn', 'data': dict(button=axis, down=value)}
        else:
            event = {'type': 'rel', 'data': dict(axis=axis, value=value)}
        events.append(event)
        (guest.directory / 'inputs.json').write_text(json.dumps(events, indent=2))
        guest.qmp('input-send-event', events=[event])
        dx, dy = (value if axis == 'x' else 0), (value if axis == 'y' else 0)
        buttons = int(axis == 'left' and value)
        x += dx
        y += dy
        result = guest.wait(rf'mouse n={n} dx={dx} dy={dy} buttons={buttons} x={x} y={y}\n', 5)
        trace.append(result[0].strip())
        if n in (1, 3, 5, 6, len(inputs)):
            label = {1:'moved', 3:'right', 5:'pressed', 6:'released'}.get(n, 'final')
            guest.registers(label, mode == 'irq', interruptible=mode == 'irq')
            image = snapshot(guest, label, screen, x, y, buttons)
            if n == 1:
                # Two disjoint positions give a clean reference without the cursor.
                background = replace_box(initial, image, screen[0], *origin)
                check_desktop(background, *screen, log)
                covered = check_cursor(initial, background, screen[0], *origin, False, 'initial')
            covered.update(check_cursor(image, background, screen[0], x, y, buttons, label))
            assert replace_box(image, background, screen[0], x, y) == background, label
    # This route is calibrated for the pinned OVMF's 800x600 mode. Other modes
    # also need both kinds of overlap; a missed target is not a passing test.
    route = f'{screen[:2]}: cursor route must cross console ink and color bars'
    assert bytes((240, 247, 255)) in covered, route
    assert covered & {b'\xff\0\0', b'\0\xff\0', b'\0\0\xff'}, route
    log = guest.serial.read_text(errors='replace')
    assert log.count('CITROS: mouse n=') == len(inputs)
    irq = re.findall(r'irq seq=(\d+) merged=(\d+)', log)
    if mode == 'irq':
        assert 'MSI apic=0 vector=64' in log
        assert [(int(i), int(m)) for i, m in irq] == [(n, 0) for n in range(1, len(inputs)+1)]
        for n in range(1, len(inputs)+1):
            assert f'irq seq={n} merged=0\nCITROS: mouse n={n} ' in log
    else:
        assert not irq
    (guest.directory / 'reports.txt').write_text('\n'.join(trace)+'\n')
    print(f'{mode}: {len(inputs)} live reports, all positions/buttons and restored backgrounds verified')
    return trace


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--evidence', type=Path, default=Path('target/input-check'))
    args = parser.parse_args()
    normal = (ESP / 'kernel.elf').read_bytes()
    exceptions(args.evidence, normal)
    with launch(args.evidence / 'empty', normal, XHCI) as guest:
        check_pci(guest)
        guest.wait('CITROS: no mouse; idle')
        regs = guest.registers('empty', True)
        check_memory(guest.serial.read_text(errors='replace'), regs)
    with launch(args.evidence / 'poll', variant('poll'), MOUSE) as guest:
        baseline = exercise(guest, 'poll')
    with launch(args.evidence / 'irq', normal, MOUSE) as guest:
        interrupted = exercise(guest, 'irq')
        assert interrupted == baseline
    for file in ['inputs.json', 'reports.txt', 'initial.png', 'moved.png', 'right.png',
                 'pressed.png', 'released.png', 'final.png']:
        poll = (args.evidence / 'poll' / file).read_bytes()
        irq = (args.evidence / 'irq' / file).read_bytes()
        assert irq == poll, file
        print(f'poll == irq: {file} sha256={sha256(irq).hexdigest()}')
    print('Polling and IRQ matched: 18 inputs/reports, six screens, final', baseline[-1])
