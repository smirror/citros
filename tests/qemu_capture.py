"""Inspect the running QEMU guest via a local QMP socket, not a host screenshot."""

import json
from pathlib import Path
import re
import socket
import struct
import zlib


def command(stream, name, **args):
    stream.write(json.dumps({"execute": name, "arguments": args}).encode() + b"\n")
    while True:
        reply = json.loads(stream.readline())
        if "event" in reply:
            assert reply["event"] not in ("RESET", "SHUTDOWN"), reply
            continue
        assert "return" in reply, reply
        return reply["return"]


def check_console(pixels, width, height, entries, stride):
    # Read the pixels, not a second serial echo. The shared glyph shapes are
    # the reference; placement, line order and expected text are independent.
    font = (Path(__file__).resolve().parents[1] / 'kernel/src/font.rs').read_text()
    glyphs = [list(map(int, row.split(','))) for row in
              re.findall(r'^    \[([0-9, ]+)\],', font, re.MULTILINE)]
    assert len(glyphs) == 95
    lines = [' Hello, CitrOS!', f' Display: {width}x{height}',
             f' Memory map: {entries} entries', f' Descriptor: {stride} bytes', ' Kernel ready']
    assert width >= 480 and height >= 132
    left = (width - 480) // 2
    for row, line in enumerate(lines):
        for dy in range(20):
            y = 32 + 20 * row + dy
            start = (y * width + left) * 3
            expected = bytearray()
            for ch in line.ljust(40):
                bits = glyphs[ord(ch) - 32][(dy - 3) // 2] if 3 <= dy < 17 else 0
                paper = bytes((12, 24, 42))
                expected += paper
                for mask in (16, 8, 4, 2, 1):
                    expected += (bytes((240, 247, 255)) if bits & mask else paper) * 2
                expected += paper
            assert pixels[start:start + len(expected)] == expected, (line, y)
    print('QMP console after scrolling:', ' |'.join(lines))


def capture(sock_path, png, registers, width, height, entries, descriptor_size):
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
    pixels = save_screen(ppm, png, width, height)
    check_desktop(pixels, width, height, entries, descriptor_size)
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


def check_desktop(pixels, width, height, entries, descriptor_size):
    for x, color in zip([width // 6, width // 2, width * 5 // 6],
                        [b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"]):
        for y in [0, height // 2, height - 1]:
            index = (y * width + x) * 3
            assert pixels[index:index+3] == color, (x, y, pixels[index:index+3])
    print(f"QMP screendump {width}x{height}: red, green, blue verified in 3 rows")
    check_console(pixels, width, height, entries, descriptor_size)
