"""Inspect the running QEMU guest via a local QMP socket, not a host screenshot."""

import json
from pathlib import Path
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


def capture(sock_path, png, width, height):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(str(sock_path))
        with client.makefile("rwb", buffering=0) as stream:
            assert "QMP" in json.loads(stream.readline())
            command(stream, "qmp_capabilities")
            assert command(stream, "query-status")["running"]
            regs = command(stream, "human-monitor-command", **{"command-line": "info registers"})
            ppm = Path(sock_path).with_suffix(".ppm")
            command(stream, "screendump", filename=str(ppm))
    with ppm.open("rb") as image:
        assert image.readline().strip() == b"P6"
        assert list(map(int, image.readline().split())) == [width, height]
        assert image.readline().strip() == b"255"
        pixels = image.read()
    assert len(pixels) == 3 * width * height
    for x, color in zip([width // 6, width // 2, width * 5 // 6],
                        [b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"]):
        for y in [0, height // 2, height - 1]:
            index = (y * width + x) * 3
            assert pixels[index:index+3] == color, (x, y, pixels[index:index+3])
    print(f"QMP screendump {width}x{height}: red, green, blue verified in 3 rows")
    # Preserve the actual framebuffer, losslessly encoded, without Pillow.
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    stride = width * 3
    rows = b"".join(b"\0" + pixels[i:i+stride] for i in range(0, len(pixels), stride))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
    return regs
