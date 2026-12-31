"""Cross-check the final kernel memory log against the running CPU, not the earlier CSV."""

import json
import re
import struct

PAGE = 4096
HEX = r'(0x[\da-fA-F]+)'
SPAN = rf'\[{HEX},{HEX}\)'


def check_memory(log: str, regs: str, *, heap_probe=False) -> tuple[int, int, int]:
    def one(pattern):
        matches = list(re.finditer(r'CITROS: ' + pattern + r'\r?$', log, re.M))
        assert len(matches) == 1, (pattern, matches)
        return tuple(int(n, 0) for n in matches[0].groups())

    def register(name):
        match = re.search(rf'\b{name}=\s*([\da-fA-F]+)', regs)
        assert match, name
        return int(match[1], 16)

    counts = one(r'pages candidate=(\d+) reserved=(\d+) unreported=(\d+)')
    runs = {'candidate': [], 'reserved': [], 'unreported': []}
    cursor = 0
    previous = None
    for line in log.splitlines():
        if line.startswith('CITROS: run '):
            match = re.fullmatch(r'CITROS: run (\w+) ' + SPAN, line)
            assert match, line
            kind, start, end = match.groups()
            start, end = int(start, 16), int(end, 16)
            assert kind in runs and kind != previous, line
            assert cursor == start < end and end % PAGE == 0, line
            runs[kind].append((start, end))
            cursor, previous = end, kind
    totals = tuple(sum(b - a for a, b in spans) // PAGE for spans in runs.values())
    assert totals == counts and previous != 'unreported', (totals, counts)

    protected = {(int(a, 16), int(b, 16)) for a, b in
                 re.findall(r'CITROS: protect ' + SPAN + r'\r?$', log, re.M)}
    assert len(protected) == log.count('CITROS: protect '), protected
    for start, end in protected:
        assert start < end, (start, end)
        for a, b in runs['candidate']:
            assert b <= start or end <= a, (a, b, start, end)

    kernel, limit, entry = one(rf'ELF {SPAN} entry={HEX}')
    assert kernel <= entry < limit and kernel <= register('RIP') < limit
    stack, top = one(r'exited .* stack=' + SPAN)
    entries, stride, base = one(r'bootinfo \d+x\d+ entries=(\d+) stride=(\d+) map=' + HEX)
    assert stack <= register('RSP') < top == base and entries > 0 and stride >= 40
    # The loader puts BootInfo one page before the stack, then the final map.
    handoff = [(a, b) for a, b in protected if a == stack - PAGE and b >= base + entries * stride]
    assert len(handoff) == 1, protected
    for start, end in [(kernel, limit), *handoff]:
        assert any(a <= start < end <= b for a, b in runs['reserved']), (start, end)

    required = {(0, 1 << 20), (kernel, limit), *handoff, (0xfee00000, 0xfee00000 + PAGE)}
    for bar in re.findall(r'CITROS: xhci \d+:\d+\.\d+ bar=' + HEX, log):
        address = int(bar, 16)
        required.add((address, address + 0x4000))
    assert required <= protected, required - protected
    # GOP reports geometry but not its physical base.
    height, pitch = one(r'GOP \d+x(\d+) stride=(\d+) \w+')
    assert any(b - a >= height * pitch * 4 for a, b in protected - required), protected

    old, root, active, tables = one(rf'paging old={HEX} root={HEX} active={HEX} tables=(\d+)')
    assert old // PAGE and old // PAGE != root // PAGE and root % PAGE == 0, (old, root)
    assert root == active == register('CR3'), regs
    assert kernel <= root < root + tables * PAGE <= limit, (root, tables)
    for name in ('GDT', 'IDT'):
        match = re.search(rf'\b{name}=\s*([\da-fA-F]+)\s+([\da-fA-F]+)', regs)
        assert match, name
        address, last = (int(n, 16) for n in match.groups())
        assert kernel <= address <= address + last < limit, match[0]

    heap, end = one(r'heap frames ' + SPAN + r' reused')
    assert heap % PAGE == end % PAGE == 0
    assert any(a <= heap < end <= b for a, b in runs['candidate']), (heap, end)
    box, used, reclaimed = one(rf'Box={HEX} Vec=128 used=(\d+) reclaimed={HEX} live=0')
    if heap_probe:
        size, pages, recovered = one(rf'heap-probe exhausted=(\d+) new=denied grow=denied '
                                     rf'preserved=(\d+) recovered={HEX} live=0')
        assert size == end - heap == pages * PAGE == 262144 and recovered == heap
    else:
        assert 'heap-probe' not in log and 'exhausted' not in log
    assert heap == box == reclaimed and 8 + 128 * 4 <= used <= end - heap, (box, used, reclaimed)
    return counts


def read_handoff(regs, read_physical):
    """Reconstruct the no-xHCI boot panel inputs from the halted guest, without COM1."""
    # src/handoff.rs: BootInfo page, 16 stack pages, final map. Don't assume
    # the idle function uses less than one page of stack, or a fixed RAM size.
    rsp = int(re.search(r'\bRSP=([\da-fA-F]+)', regs)[1], 16)
    stack_pages = 16
    for depth in range(stack_pages, 0, -1):
        address = (rsp // PAGE - depth) * PAGE
        if address < 0:
            continue
        info = read_physical(address, 128)
        # x86-64 repr(C) BootInfo: framebuffer, map, kernel, handoff, stack.
        kernel, span, handoff, capacity, sp, stack_len = struct.unpack_from('<6Q', info, 80)
        if handoff == address and sp == address + PAGE and stack_len == stack_pages * PAGE:
            break
    else:
        raise AssertionError(f'no BootInfo backing RSP={rsp:#x}')
    fb, length, width, height, pitch, fmt = struct.unpack_from('<5QI', info)
    base, size, stride, version = struct.unpack_from('<3QI', info, 48)
    assert sp <= rsp < sp + stack_len == base
    assert capacity % PAGE == 0 and base + size <= handoff + capacity <= 1 << 47
    assert version == 1 and 40 <= stride <= size <= 1 << 20 and size % stride == 0
    assert kernel % PAGE == span % PAGE == 0 and 0 < kernel < kernel + span <= 1 << 47
    assert fmt in (0, 1) and 0 < width <= pitch and height > 0
    assert 0 < fb and pitch * height * 4 <= length and fb + length <= 1 << 47
    protected = [(0, 1 << 20), (kernel, kernel + span), (handoff, handoff + capacity),
                 (fb, fb + length), (0xfee00000, 0xfee01000)]
    data = read_physical(base, size)
    assert len(data) == size
    descriptors = []
    for offset in range(0, size, stride):
        kind, addr, pages, attrs = struct.unpack_from('<I4xQ8xQQ', data, offset)
        assert addr % PAGE == 0 and pages > 0 and addr + pages * PAGE < 1 << 64
        descriptors.append((addr, addr + pages * PAGE, kind, attrs))
    # Independent boundary sweep. Every transition in the map or reservations
    # splits a segment. A missing descriptor always means an unreported hole.
    limit = max(b for _, b, _, _ in descriptors)
    edges = {0} | {n for d in descriptors for n in d[:2]}
    for a, b in protected:
        edges.update((min(limit, a // PAGE * PAGE), min(limit, (b + PAGE-1) // PAGE * PAGE)))
    edges = sorted(edges)
    expected = []
    for a, b in zip(edges, edges[1:]):
        covered = [(kind, attr) for lo, hi, kind, attr in descriptors if lo <= a < hi]
        if not covered:
            label = 'unreported'
        elif (any(lo < b and a < hi for lo, hi in protected)
              or any(k != 7 or attr >> 63 for k, attr in covered)):
            label = 'reserved'
        else:
            label = 'candidate'
        if expected and expected[-1][0] == label:
            _, a, _ = expected.pop()
        expected.append((label, a, b))
    counts = tuple(sum((b - a) // PAGE for label, a, b in expected if label == kind)
                   for kind in ('candidate', 'reserved', 'unreported'))
    return dict(framebuffer=[fb, length, width, height, pitch, fmt], map=[base, size, stride, version],
                descriptors=descriptors, protected=protected, runs=expected, counts=counts,
                kernel=[kernel, kernel + span], stack=[sp, sp + stack_len], bootinfo=handoff)


def inspect_handoff(log, regs, read_physical, evidence):
    """Additionally check the launcher's serial diagnostics and actual page tables."""
    def fields(pattern):
        return tuple(int(n, 0) for n in re.search('CITROS: ' + pattern, log).groups())

    result = read_handoff(regs, read_physical)
    fb, _, width, height, pitch, fmt = result['framebuffer']
    base, size, stride, _ = result['map']
    kernel, limit = result['kernel']
    protected = result['protected']
    expected = result['runs']
    assert fields(r'exited .* stack=' + SPAN) == tuple(result['stack'])
    assert fields(r'bootinfo (\d+)x(\d+) entries=(\d+) stride=(\d+) map=' + HEX) == (
        width, height, size // stride, stride, base)
    assert f'GOP {width}x{height} stride={pitch} {("Rgb", "Bgr")[fmt]}' in log
    assert set(protected) == {(int(a, 16), int(b, 16)) for a, b in
                              re.findall('CITROS: protect ' + SPAN, log)}
    reported = [(k, int(a, 16), int(b, 16)) for k, a, b in
                re.findall(r'CITROS: run (\w+) ' + SPAN, log)]
    assert expected == reported, (expected, reported)

    # Walk the actual CR3 root and every 4 KiB leaf covering live ranges,
    # including all 64 heap pages, rather than relying on successful Vec reserve.
    root = int(re.search(r'CR3=([\da-fA-F]+)', regs)[1], 16)
    tables, = fields(r'paging .* tables=(\d+)')
    assert kernel <= root < root + tables * PAGE <= limit and tables <= 48
    pool = read_physical(root, tables * PAGE)
    heap = fields(r'heap frames ' + SPAN)
    assert heap[1] - heap[0] == 64 * PAGE
    verified = 0
    for low, high in [*protected[1:], heap]:
        device = low in (fb, 0xfee00000)
        for addr in range(low // PAGE * PAGE, high, PAGE):
            table = root
            for shift in (39, 30, 21, 12):
                index = (addr >> shift) & 511
                assert root <= table < root + len(pool)
                entry, = struct.unpack_from('<Q', pool, table - root + 8 * index)
                assert entry & 0x87 == 3, (addr, shift, entry)
                table = entry & 0x000f_ffff_ffff_f000
            assert table == addr and entry & 24 == (24 if device else 0)
            verified += 1
    result.update(root=root, tables=tables, heap=heap, identity_pages=verified)
    evidence.write_text(json.dumps(result, indent=2))
    print(f'QMP: {len(result["descriptors"])} final descriptors, {len(expected)} runs, '
          f'{verified} identity pages incl. 64 heap pages verified')
