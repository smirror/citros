"""Host-only checks for the decoded panel against a synthetic x86-64 handoff."""

import struct
import unittest

from memory_checks import PAGE, read_handoff
from qemu_screen import verify_panel

INFO = 384 * PAGE
STACK = INFO + PAGE
BASE = STACK + 16 * PAGE
STRIDE = 48
FB = [0x80000000, 1024 * 768 * 4, 1024, 768, 1024, 1]
# EFI type, first page, page count, attributes. Pages 512..519 are absent.
MAP = [(7, 0, 512, 8), (7, 520, 8, 8 | (1 << 63)), (7, 528, 8, 8)]


def snapshot(descriptors=MAP, rsp=BASE - 37, corrupt=None):
    ram = bytearray(18 * PAGE)
    struct.pack_into('<5QI', ram, 0, *FB)
    struct.pack_into('<3QI', ram, 48, BASE, len(descriptors) * STRIDE, STRIDE, 1)
    struct.pack_into('<6Q', ram, 80, 320 * PAGE, 32 * PAGE, INFO, len(ram), STACK, 16 * PAGE)
    for i, (kind, page, pages, attrs) in enumerate(descriptors):
        struct.pack_into('<I4xQ8xQQ', ram, BASE - INFO + i * STRIDE, kind, page * PAGE, pages, attrs)
    if corrupt:
        offset, value = corrupt
        struct.pack_into('<Q', ram, offset, value)

    def physical(address, size):
        data = bytearray(size)
        lo, hi = max(address, INFO), min(address + size, INFO + len(ram))
        if lo < hi:
            data[lo-address:hi-address] = ram[lo-INFO:hi-INFO]
        return bytes(data)

    return read_handoff(f'RBP=0000000000000000 RSP={rsp:016x}\nCR3=0000000000141000', physical)


def panel(runs='RCRCRCURC', counts=(214, 314, 8), entries=3, stride=48):
    c, r, u = counts
    return [' Hello, CitrOS!', ' Display: 1024x768', ' GOP: Bgr  stride: 1024 px',
            f' Memory map: {entries} entries', f' Descriptor: {stride} bytes',
            f' Runs: {runs}', f' C candidate: {c} pages', f' R reserved: {r} pages',
            f' U unreported: {u} pages', ' Kernel ready']


class ScreenTests(unittest.TestCase):
    def test_handoff(self):
        boundaries = [0, 256, 320, 352, 384, 402, 512, 520, 528, 536]
        labels = 'reserved candidate reserved candidate reserved candidate unreported reserved candidate'
        runs = [(label, a * PAGE, b * PAGE) for label, a, b in
                zip(labels.split(), boundaries, boundaries[1:])]
        for rsp in (STACK, STACK + 7 * PAGE + 123, BASE - 1):
            with self.subTest(rsp=rsp):
                s = snapshot(rsp=rsp)
                self.assertEqual(s['framebuffer'], FB)
                self.assertEqual(s['map'], [BASE, 144, 48, 1])
                self.assertEqual(s['descriptors'], [(p * PAGE, (p + n) * PAGE, k, a)
                                                    for k, p, n, a in MAP])
                self.assertCountEqual(s['protected'], [(0, 1 << 20), (320 * PAGE, 352 * PAGE),
                                                       (INFO, BASE + PAGE), (FB[0], FB[0] + FB[1]),
                                                       (0xfee00000, 0xfee01000)])
                self.assertEqual(s['runs'], runs)
                self.assertEqual(s['counts'], (214, 314, 8))
                verify_panel(panel(), s)

    def test_swapped_counts_same_total(self):
        s = snapshot()
        with self.assertRaises(AssertionError):
            verify_panel(panel(counts=(314, 214, 8)), s)

    def test_wrong_runs_only(self):
        s = snapshot()
        with self.assertRaises(AssertionError):
            verify_panel(panel(runs='RCRCURCRC'), s)

    def test_wrong_map_fields(self):
        s = snapshot()
        for lines in (panel(entries=4), panel(stride=40)):
            with self.subTest(lines=lines), self.assertRaises(AssertionError):
                verify_panel(lines, s)

    def test_uart_variants_use_their_own_map(self):
        com1 = snapshot()
        none = snapshot([MAP[0], (7, 520, 8, 8), MAP[2]])
        before, after = panel(), panel('RCRCRCUC', (222, 306, 8))
        verify_panel(before, com1)
        verify_panel(after, none)
        with self.assertRaises(AssertionError):
            verify_panel(after, com1)
        with self.assertRaises(AssertionError):
            verify_panel(before, none)

    def test_run_display_limit(self):
        extra = [(7 if i % 2 else 4, 536 + i, 1, 8) for i in range(22)]
        prefix = 'RCRCRCURC' + 'RC' * 11
        exact = snapshot(MAP + extra)
        longer = snapshot(MAP + extra + [(4, 558, 7, 8)])
        verify_panel(panel(prefix, (225, 325, 8), 25), exact)
        verify_panel(panel(prefix + '+', (225, 332, 8), 26), longer)
        with self.assertRaises(AssertionError):
            verify_panel(panel(prefix + '+', (225, 325, 8), 25), exact)
        with self.assertRaises(AssertionError):
            verify_panel(panel(prefix, (225, 332, 8), 26), longer)
        with self.assertRaises(AssertionError):
            verify_panel(panel(prefix + '+', (225, 325, 8), 26), longer)

    def test_malformed_handoff(self):
        for offset, value in [(56, 143), (64, 0), (72, 2), (112, STACK + PAGE),
                              (BASE - INFO + 8, 1), (BASE - INFO + 24, 0)]:
            with self.subTest(offset=offset), self.assertRaises(AssertionError):
                snapshot(corrupt=(offset, value))


if __name__ == '__main__':
    unittest.main(verbosity=2)
