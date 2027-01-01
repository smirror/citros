"""Live USB boot keyboard + mouse: compare guest reports and every desktop pixel."""

import argparse
import json
from pathlib import Path
import re

from qemu_capture import check_desktop
from qemu_input import ESP, XHCI, launch, snapshot, variant
from qemu_windows import WIDTH, HEIGHT, NOTES, PALETTE, check_frame, controls, desktop


# QMP qcodes and USB keyboard usage IDs are independent of the guest decoder.
USAGE = {ch: 4+i for i, ch in enumerate('abcdefghijklmnopqrstuvwxyz')}
USAGE.update({'1': 30, '2': 31, 'ret': 40, 'backspace': 42, 'spc': 44, 'dot': 55})
SHIFT = {'shift': 2, 'shift_r': 32}


class Session:
    def __init__(self, guest, reports):
        self.guest = guest
        self.reports = reports
        self.inputs = []
        self.expected = {}
        self.mouse = self.keyboard = 0
        self.tip, self.down = (266, 75), False
        self.modifiers = self.usage = 0

    def send(self, events, *expected):
        self.inputs.append(dict(events=events, expected=expected))
        (self.guest.directory / 'inputs.json').write_text(json.dumps(self.inputs, indent=2))
        self.guest.qmp('input-send-event', events=events)
        # Canonical order for cross-mode comparison. serial.log retains wire order.
        for report in expected:
            ack = self.guest.wait('CITROS: ' + re.escape(report) + r'\n', 5)
            self.reports.write(ack[0])

    def mouse_to(self, x, y, down=False):
        start = (None, self.tip, self.down)
        for events, dx, dy, pressed, nx, ny in controls(start, (None, (x, y), down)):
            self.mouse += 1
            self.send(events, f'mouse n={self.mouse} dx={dx} dy={dy} buttons={int(pressed)} x={nx} y={ny}')
        self.tip, self.down = (x, y), down

    def key(self, name, down, *, move_x=0):
        if name in SHIFT:
            self.modifiers = SHIFT[name] if down else 0
        else:
            assert self.usage == (0 if down else USAGE[name])
            self.usage = USAGE[name] if down else 0
        key = dict(type='qcode', data=name)
        packet = [self.modifiers, 0, self.usage, 0, 0, 0, 0, 0]
        data = ', '.join(f'{b:02x}' for b in packet)
        self.keyboard += 1
        events = [dict(type='key', data=dict(key=key, down=down))]
        expected = [f'keyboard n={self.keyboard} data=[{data}]']
        if move_x:
            assert not self.down
            x, y = self.tip
            self.tip = (x + move_x, y)
            self.mouse += 1
            events.append(dict(type='rel', data=dict(axis='x', value=move_x)))
            expected.append(f'mouse n={self.mouse} dx={move_x} dy=0 buttons=0 x={x+move_x} y={y}')
        self.send(events, *expected)

    def tap(self, *names):
        for name in names:
            self.key(name, True)
            self.key(name, False)


def run(guest, mode):
    irq = mode == 'irq'
    out = guest.directory
    screen = tuple(map(int, guest.wait(r'bootinfo (\d+)x(\d+) entries=(\d+) stride=(\d+)').groups()))
    assert screen[:2] == (WIDTH, HEIGHT)
    guest.wait(f'keyboard ready {mode}\n')
    guest.wait(f'mouse ready {mode} x=266 y=75\n')
    devices = re.findall(r'CITROS: HID (\w+) slot=(\d+)', guest.serial.read_text(errors='replace'))
    order = ['Mouse', 'Keyboard'] if irq else ['Keyboard', 'Mouse']
    assert devices == list(zip(order, ['1', '2'])), devices
    mouse = re.search(r'Mouse #(\d+): QEMU HID Mouse', guest.monitor('info mice'))
    assert mouse
    guest.monitor('mouse_set ' + mouse[1])
    assert '* Mouse #' + mouse[1] in guest.monitor('info mice')

    with (out / 'reports.txt').open('w', buffering=1) as reports:
        s = Session(guest, reports)
        background = None

        # Explicit text and origins, never inferred from the guest or its key map.
        def frame(label, text, front=0, notes=NOTES):
            nonlocal background
            state = (label, s.tip, s.down, front, notes, PALETTE)
            s.expected[label] = dict(text=text, tip=s.tip, left=s.down, front=front,
                                     notes=notes, palette=PALETTE, inputs=len(s.inputs))
            (out / 'expected.json').write_text(json.dumps(s.expected, indent=2))
            if label in ('initial', 'drag', 'ignored', 'final'):
                guest.registers(label, irq, interruptible=irq)
            image = snapshot(guest, label, screen, *s.tip, s.down)
            if label == 'initial':
                return image, state
            if label == 'moved':
                background = desktop(initial, image)
                check_desktop(background, *screen, guest.serial.read_text(errors='replace'))
                check_frame(initial, background, start, editor='')
            check_frame(image, background, state, editor=text)

        initial, start = frame('initial', '', 1)
        s.mouse_to(266, 165)
        frame('moved', '', 1)
        s.key('x', True)  # Held across focus change; must not appear on release.
        s.mouse_to(270, 380, True)
        s.mouse_to(270, 380)
        s.key('x', False)
        frame('released', '')
        s.tap('backspace')
        frame('empty', '')
        s.key('shift', True)
        s.key('h', True)
        s.key('shift', False)  # H is still held, not a second press.
        s.key('h', False)
        s.tap('i', 'spc', '2')
        s.key('shift_r', True)
        s.tap('1')
        s.key('shift_r', False)
        frame('shift', 'Hi 2!')
        s.tap('ret', 'a', 'a', 'backspace')
        frame('edited', 'Hi 2!\na')
        s.mouse_to(260, 350, True)  # Grab Notes at offset (68,14).
        s.mouse_to(380, 410, True)
        s.tap('b')
        frame('drag', 'Hi 2!\nab', notes=(312, 396))
        s.mouse_to(260, 350)
        frame('returned', 'Hi 2!\nab')
        s.mouse_to(510, 460, True)
        s.mouse_to(510, 460)
        s.tap('z')
        frame('ignored-char', 'Hi 2!\nab', 1)
        s.tap('backspace')
        frame('ignored-delete', 'Hi 2!\nab', 1)
        s.tap('ret')
        frame('ignored', 'Hi 2!\nab', 1)
        s.mouse_to(300, 390, True)
        s.mouse_to(300, 390)
        s.tap(*'cdefghijklmnop')
        line = 'Hi 2!\nabcdefghijklmnop'
        frame('edge', line)
        s.tap('q')
        frame('wrap', line + '\nq')
        s.tap('backspace')
        frame('unwrap', line)
        s.tap('ret')
        frame('newline', line + '\n')
        s.tap('backspace')
        frame('join', line)
        s.tap('ret', *'abcdefghijklmnop')
        full = line + '\nabcdefghijklmnop'
        frame('full', full)
        s.tap('z', 'ret')
        frame('bounded', full)
        s.tap('backspace', 'dot')
        frame('corrected', full[:-1] + '.')
        # Deliver to both devices in one QMP command. Completion order is not
        # fixed and one interrupt may cover both reports.
        s.key('backspace', True, move_x=40)
        # Wait for the shared ring to drain before testing a separate wakeup.
        guest.registers('mixed', irq, interruptible=irq)
        mixed_log = guest.serial.read_text(errors='replace')
        s.key('backspace', False)
        frame('final', full[:-1])

    log = guest.serial.read_text(errors='replace')
    actual = re.findall(r'^CITROS: ((?:mouse|keyboard) n=.*)$', log, re.MULTILINE)
    assert (s.keyboard, s.mouse, len(s.expected)) == (114, 24, 20)
    offset = 0
    for record in s.inputs:
        group = record['expected']
        assert sorted(actual[offset:offset+len(group)]) == sorted(group), record
        offset += len(group)
    assert len(actual) == offset
    assert log.count('CITROS: loader\n') == 1 and 'failed:' not in log
    seq = re.findall(r'irq seq=(\d+) merged=(\d+)', log)
    if irq:
        assert 'MSI apic=0 vector=64' in log
        assert len(s.inputs) <= len(seq) <= len(actual)
        assert seq == [(str(n), '0') for n in range(1, len(seq)+1)]
        single = s.expected['corrected']['inputs']
        for n, report in enumerate(actual[:single], 1):
            assert f'irq seq={n} merged=0\nCITROS: {report}\n' in log
        assert f'irq seq={single+1} merged=0\nCITROS: {actual[single]}\n' in mixed_log
        assert mixed_log.count('irq seq=') in (single+1, single+2)
        assert log.startswith(mixed_log)
        assert log[len(mixed_log):] == f'CITROS: irq seq={len(seq)} merged=0\nCITROS: {actual[-1]}\n'
    else:
        assert not seq
    print(f'{mode}: {s.keyboard} keyboard + {s.mouse} mouse reports, {len(s.expected)} frames verified')
    return list(s.expected)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--evidence', type=Path, default=Path('target/keyboard-check'))
    out = parser.parse_args().evidence
    mouse = ['-device', 'usb-mouse,id=mouse,bus=xhci.0']
    keyboard = ['-device', 'usb-kbd,id=kbd,bus=xhci.0']
    # Reverse the root port assignments to catch hard-coded slot numbers.
    with launch(out / 'poll', variant('poll'), XHCI + keyboard + mouse) as guest:
        labels = run(guest, 'poll')
    with launch(out / 'irq', (ESP / 'kernel.elf').read_bytes(), XHCI + mouse + keyboard) as guest:
        irq_labels = run(guest, 'irq')
        assert labels == irq_labels
    for file in ['inputs.json', 'expected.json', 'reports.txt'] + [s+'.png' for s in labels]:
        assert (out / 'poll' / file).read_bytes() == (out / 'irq' / file).read_bytes(), file
    print('Polling and IRQ matched: keyboard and mouse inputs, reports, editor states and full frames')
