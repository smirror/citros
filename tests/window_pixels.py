"""Independent, back-to-front reference for the two opaque desktop windows."""

from hashlib import sha256
from pathlib import Path
import re


def sprite(index, active, editor=None):
    font = (Path(__file__).resolve().parents[1] / 'kernel/src/font.rs').read_text()
    glyphs = [list(map(int, row.split(','))) for row in
              re.findall(r'^    \[([0-9, ]+)\],', font, re.MULTILINE)]
    assert len(glyphs) == 95
    # Pin the reviewed 5x7 rows, so a changed glyph cannot change both oracles.
    bitmap = bytes(bits for glyph in glyphs for bits in glyph)
    assert sha256(bitmap).hexdigest() == 'fc447ad623f76335ef3cd0c6dfd903e54fb57011ff0e72a36513a9e103183c99'
    frame = ((132, 55, 32), (18, 75, 87))[index]
    pixels = bytearray(frame) * (248 * 144)

    def rect(x, y, width, height, color):
        scan = bytes(color) * width
        for row in range(y, y + height):
            start = (248 * row + x) * 3
            pixels[start:start + len(scan)] = scan

    def text(x, y, line, color):
        for ch in line:
            for row, bits in enumerate(glyphs[ord(ch) - 32]):
                for col, mask in enumerate((16, 8, 4, 2, 1)):
                    if bits & mask:
                        rect(x + 2 * col, y + 2 * row, 2, 2, color)
            x += 12

    if active:
        fill = ((175, 70, 36), (19, 106, 118))[index]
        ink = (255, 255, 255)
    else:
        fill = ((255, 213, 171), (173, 227, 225))[index]
        ink = frame
    rect(2, 2, 244, 28, fill)
    text(14, 9, ('Notes', 'Palette')[index], ink)
    left = (86, 110)[index]
    for y in (13, 17):
        rect(left, y, 234 - left, 2, ink)

    if index == 0:
        rect(2, 32, 244, 110, (255, 249, 225))
        for y in (62, 98, 134):
            rect(2, y, 244, 1, (200, 210, 203))
        rect(23, 32, 2, 110, (239, 164, 143))
        lines = ('Meet at the pier', 'before sunset.', 'Bring a camera!')
        if editor is not None:
            lines = editor.split('\n')
            assert len(lines) <= 3 and all(len(line) <= 16 for line in lines)
            if active:
                rect(34 + len(lines[-1]) * 12, 42 + (len(lines)-1) * 36, 2, 16, (175, 70, 36))
        for y, line in zip((43, 79, 115), lines):
            text(36, y, line, (56, 47, 53))
    else:
        rect(2, 32, 244, 110, (237, 247, 249))
        text(18, 45, 'Harbor sunset', frame)
        sky = [(255, 205, 90), (255, 157, 75), (246, 103, 83),
               (212, 73, 104), (152, 66, 121), (88, 53, 112)]
        sea = [(110, 219, 197), (35, 178, 170), (20, 144, 167),
               (34, 109, 157), (45, 75, 131), (32, 42, 81)]
        for y, colors in ((70, sky), (100, sea)):
            for column, color in enumerate(colors):
                rect(18 + 36 * column, y, 32, 26, color)
    return bytes(pixels)
