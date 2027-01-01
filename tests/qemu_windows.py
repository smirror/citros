"""Live window stacking and dragging on the pinned 800x600 QEMU desktop."""

import argparse
import json
from pathlib import Path
import re

from qemu_capture import check_desktop
from qemu_input import ARROW, ESP, MOUSE, launch, replace_box, snapshot, variant
from window_pixels import sprite


WIDTH, HEIGHT = 800, 600
W, H = 248, 144
NOTES, PALETTE = (192, 336), (360, 408)

# Absolute cursor targets. Move first, then change the button if needed. The
# last three fields are hand-calculated expectations, not guest observations.
# label, tip, left, front, Notes origin, Palette origin
ROUTE = [
    ('initial', (266, 75), False, 1, NOTES, PALETTE),
    ('moved', (266, 165), False, 1, NOTES, PALETTE),
    # Both windows contain this tip. Grab Palette at (40,12).
    ('overlap', (400, 420), True, 1, NOTES, PALETTE),
    ('across-notes', (320, 364), True, 1, NOTES, (280, 352)),
    ('returned', (400, 420), False, 1, NOTES, PALETTE),
    # First body row raises Notes but cannot drag; now Notes covers the
    # Palette title, even on a fresh press in the overlap.
    ('body', (270, 368), True, 0, NOTES, PALETTE),
    ('body-held', (400, 420), True, 0, NOTES, PALETTE),
    ('body-up', (400, 420), False, 0, NOTES, PALETTE),
    ('covered-title', (400, 420), True, 0, NOTES, PALETTE),
    ('no-grab', (356, 485), False, 0, NOTES, PALETTE),
    # Arrow overlaps Palette but the tip is outside both windows.
    ('background', (356, 485), True, 0, NOTES, PALETTE),
    ('background-up', (500, 425), False, 0, NOTES, PALETTE),
    # Exposed Palette title, offset (140,17), across the console to (0,0).
    ('palette-down', (500, 425), True, 1, NOTES, PALETTE),
    ('console', (360, 117), True, 1, NOTES, (220, 100)),
    ('top-left', (20, 5), True, 1, NOTES, (0, 0)),
    ('palette-up', (20, 5), False, 1, NOTES, (0, 0)),
    ('palette-free', (102, 29), False, 1, NOTES, (0, 0)),
    ('palette-again', (102, 29), True, 1, NOTES, (0, 0)),
    ('palette-back', (462, 437), False, 1, NOTES, PALETTE),
    # Notes title starts at (2,2). Drag across Palette and clamp both axes.
    ('notes-down', (194, 338), True, 0, NOTES, PALETTE),
    ('across-palette', (350, 396), True, 0, (348, 394), PALETTE),
    ('bottom-right', (720, 564), True, 0, (552, 456), PALETTE),
    ('notes-up', (720, 564), False, 0, (552, 456), PALETTE),
    ('notes-free', (675, 470), False, 0, (552, 456), PALETTE),
    ('notes-again', (675, 470), True, 0, (552, 456), PALETTE),
    ('notes-back', (315, 350), False, 0, NOTES, PALETTE),
    ('final', (400, 420), False, 0, NOTES, PALETTE),
]


def controls(start, end):
    _, (x, y), down, *_ = start
    _, (tx, ty), pressed, *_ = end
    while (x, y) != (tx, ty):
        dx, dy = (max(-100, min(100, d)) for d in (tx-x, ty-y))
        x, y = x+dx, y+dy
        events = [{'type': 'rel', 'data': dict(axis=axis, value=value)}
                  for axis, value in [('x', dx), ('y', dy)] if value]
        yield events, dx, dy, down, x, y
    if pressed != down:
        event = {'type': 'btn', 'data': dict(button='left', down=pressed)}
        yield [event], 0, 0, pressed, x, y


def blit(image, x, y, pixels):
    assert len(pixels) == 3 * W * H
    for row in range(H):
        i = 3 * ((y + row) * WIDTH + x)
        j = 3 * row * W
        image[i:i+3*W] = pixels[j:j+3*W]


def desktop(initial, moved):
    # The panel depends on this guest's memory map. Recover its cells from
    # disjoint cursor positions and verify them against the boot log. Build
    # every other pixel independently, even outside the initial window pair.
    panel = replace_box(initial, moved, WIDTH, *ROUTE[0][1])
    bars = b'\xff\0\0' * 267 + b'\0\xff\0' * 267 + b'\0\0\xff' * 266
    background = bytearray(bars * HEIGHT)
    for y in range(32, 232):
        i = 3 * (y * WIDTH + 160)
        background[i:i+480*3] = panel[i:i+480*3]
    return background


def check_frame(image, background, state, *, editor=None):
    label, (x, y), down, front, *origins = state
    expected = background.copy()
    for index in (1-front, front):
        blit(expected, *origins[index], sprite(index, index == front, editor))
    colors = {'#': bytes(3), '.': bytes((255, 184, 0)) if down else b'\xff'*3}
    for dy, row in enumerate(ARROW):
        for dx, part in enumerate(row):
            if part in colors:
                i = 3 * ((y+dy) * WIDTH + x+dx)
                expected[i:i+3] = colors[part]
    if image != expected:
        pixel = next(i for i, (a, b) in enumerate(zip(image, expected)) if a != b) // 3
        i = 3 * pixel
        raise AssertionError((label, pixel % WIDTH, pixel // WIDTH,
                              'actual', image[i:i+3], 'expected', expected[i:i+3]))


def run(guest, mode):
    out = guest.directory
    irq = mode == 'irq'
    screen = tuple(map(int, guest.wait(r'bootinfo (\d+)x(\d+) entries=(\d+) stride=(\d+)').groups()))
    assert screen[:2] == (WIDTH, HEIGHT), screen
    guest.wait(rf'mouse ready {mode} x=266 y=75\n')
    hid = re.search(r'Mouse #(\d+): QEMU HID Mouse', guest.monitor('info mice'))
    assert hid, 'no QEMU HID mouse'
    guest.monitor('mouse_set ' + hid[1])
    assert '* Mouse #' + hid[1] in guest.monitor('info mice')
    states = {label: dict(tip=tip, left=down, front=front, notes=notes, palette=palette)
              for label, tip, down, front, notes, palette in ROUTE}
    (out / 'expected.json').write_text(json.dumps(states, indent=2))
    inputs = []
    with (out / 'reports.txt').open('w', buffering=1) as reports:
        for step, state in enumerate(ROUTE):
            label, tip, pressed, *_ = state
            if step:
                for events, dx, dy, down, x, y in controls(ROUTE[step-1], state):
                    inputs.append(dict(target=label, events=events))
                    (out / 'inputs.json').write_text(json.dumps(inputs, indent=2))
                    guest.qmp('input-send-event', events=events)
                    n = len(inputs)
                    ack = guest.wait(rf'mouse n={n} dx={dx} dy={dy} buttons={int(down)} x={x} y={y}\n', 5)
                    reports.write(ack[0])
            if label in ('initial', 'top-left', 'bottom-right', 'final'):
                guest.registers(label, irq, interruptible=irq)
            image = snapshot(guest, label, screen, *tip, pressed)
            if step == 0:
                initial = image
                continue
            if step == 1:
                background = desktop(initial, image)
                check_desktop(background, *screen, guest.serial.read_text(errors='replace'))
                check_frame(initial, background, ROUTE[0])
            check_frame(image, background, state)
    log = guest.serial.read_text(errors='replace')
    assert len(ROUTE) == len(states) == 27, 'expected 27 distinct window snapshots'
    assert log.count('CITROS: mouse n=') == len(inputs) == 58, 'expected 58 inputs and reports'
    sequences = re.findall(r'irq seq=(\d+) merged=(\d+)', log)
    if irq:
        assert 'MSI apic=0 vector=64' in log
        assert sequences == [(str(n), '0') for n in range(1, len(inputs)+1)]
        for n in range(1, len(inputs)+1):
            assert f'irq seq={n} merged=0\nCITROS: mouse n={n} ' in log
    else:
        assert not sequences
    print(f'{mode}: {len(inputs)} reports, {len(ROUTE)} full window frames verified')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--evidence', type=Path, default=Path('target/window-check'))
    out = parser.parse_args().evidence
    normal = (ESP / 'kernel.elf').read_bytes()
    with launch(out / 'poll', variant('poll'), MOUSE) as guest:
        run(guest, 'poll')
    with launch(out / 'irq', normal, MOUSE) as guest:
        run(guest, 'irq')
    for file in ['inputs.json', 'reports.txt', 'expected.json'] + [s[0]+'.png' for s in ROUTE]:
        assert (out / 'poll' / file).read_bytes() == (out / 'irq' / file).read_bytes(), file
    print('Polling and IRQ matched: inputs, reports, expected states and all window frames')
