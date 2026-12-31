"""Inspect the running QEMU guest via a local QMP socket, not a host screenshot."""

import json
from pathlib import Path
import re
import socket
import struct
import zlib

from memory_checks import inspect_handoff


def command(stream, name, **args):
    stream.write(json.dumps({"execute": name, "arguments": args}).encode() + b"\n")
    while True:
        reply = json.loads(stream.readline())
        if "event" in reply:
            assert reply["event"] not in ("RESET", "SHUTDOWN"), reply
            continue
        assert "return" in reply, reply
        return reply["return"]


def read_console(pixels, width, height):
    # Read the pixels, not a second serial echo. The shared glyph shapes are
    # the reference; placement, line order and expected text are independent.
    font = (Path(__file__).resolve().parents[1] / 'kernel/src/font.rs').read_text()
    glyphs = [list(map(int, row.split(','))) for row in
              re.findall(r'^    \[([0-9, ]+)\],', font, re.MULTILINE)]
    cells = {}
    ink, paper = bytes((240, 247, 255)), bytes((12, 24, 42))
    for index, glyph in enumerate(glyphs):
        image = bytearray()
        for dy in range(20):
            bits = glyph[(dy - 3) // 2] if 3 <= dy < 17 else 0
            image += paper
            for mask in (16, 8, 4, 2, 1):
                image += (ink if bits & mask else paper) * 2
            image += paper
        cells[bytes(image)] = chr(32 + index)
    assert len(cells) == 95 and width >= 480 and height >= 232
    left = (width - 480) // 2
    lines = []
    for row in range(10):
        line = ''
        for column in range(40):
            start = ((32 + 20 * row) * width + left + 12 * column) * 3
            cell = b''.join(pixels[i:i+36] for i in range(start, start + 60*width, 3*width))
            assert cell in cells, (row, column, line)
            line += cells[cell]
        lines.append(line.rstrip(' '))
    print('QMP console after scrolling:', ' |'.join(lines))
    return lines


def check_console(pixels, width, height, entries, stride, log):
    actual = read_console(pixels, width, height)
    gop = re.search(rf'CITROS: GOP {width}x{height} stride=(\d+) (Rgb|Bgr)\b', log)
    pages = re.search(r'CITROS: pages candidate=(\d+) reserved=(\d+) unreported=(\d+)', log)
    runs = ''.join(s.upper() for s in re.findall(r'CITROS: run ([cru])', log))
    assert gop and int(gop[1]) >= width and pages and runs
    lines = panel_lines(width, height, gop[2], gop[1], entries, stride, runs, pages.groups())
    assert actual == lines, (actual, lines)
    return actual


def panel_lines(width, height, fmt, pitch, entries, stride, runs, counts):
    candidate, reserved, gaps = counts
    return [' Hello, CitrOS!', f' Display: {width}x{height}',
            f' GOP: {fmt}  stride: {pitch} px',
            f' Memory map: {entries} entries', f' Descriptor: {stride} bytes',
            ' Runs: ' + runs[:31] + ('+' if len(runs) > 31 else ''),
            f' C candidate: {candidate} pages', f' R reserved: {reserved} pages',
            f' U unreported: {gaps} pages', ' Kernel ready']


def physical_reader(qmp, path):
    # Keep raw guest bytes in the launcher's disposable work directory.
    def read(address, size):
        qmp('pmemsave', val=address, size=size, filename=str(path))
        snapshot = path.read_bytes()
        assert len(snapshot) == size
        return snapshot
    return read


def capture(sock_path, png, registers, width, height, entries, descriptor_size, log):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(str(sock_path))
        with client.makefile("rwb", buffering=0) as stream:
            assert "QMP" in json.loads(stream.readline())
            command(stream, "qmp_capabilities")
            assert command(stream, "query-status")["running"]
            regs = command(stream, "human-monitor-command", **{"command-line": "info registers"})
            if registers:
                registers.write_text(regs)
            ppm = Path(sock_path).with_suffix(".ppm")
            command(stream, "screendump", filename=str(ppm))

            physical = physical_reader(lambda name, **kw: command(stream, name, **kw),
                                       ppm.with_suffix('.bin'))
            inspect_handoff(log, regs, physical, png.with_suffix('.json'))
    pixels = save_screen(ppm, png, width, height)
    check_desktop(pixels, width, height, entries, descriptor_size, log)
    return regs


def save_screen(ppm, png, width, height):
    with ppm.open("rb") as image:
        assert image.readline().strip() == b"P6"
        assert list(map(int, image.readline().split())) == [width, height]
        assert image.readline().strip() == b"255"
        pixels = image.read()
    assert len(pixels) == 3 * width * height
    # Preserve the actual framebuffer, losslessly encoded, without Pillow.
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    stride = width * 3
    rows = b"".join(b"\0" + pixels[i:i+stride] for i in range(0, len(pixels), stride))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
    return pixels


def check_colors(pixels, width, height):
    for x, color in zip([width // 6, width // 2, width * 5 // 6],
                        [b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"]):
        for y in [0, height // 2, height - 1]:
            index = (y * width + x) * 3
            assert pixels[index:index+3] == color, (x, y, pixels[index:index+3])
    print(f"QMP screendump {width}x{height}: red, green, blue verified in 3 rows")


def check_desktop(pixels, width, height, entries, descriptor_size, log):
    check_colors(pixels, width, height)
    return check_console(pixels, width, height, entries, descriptor_size, log)
