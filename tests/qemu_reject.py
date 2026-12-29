"""Boot deliberately incomplete test volumes, never modifying target/esp/."""

import argparse
from pathlib import Path
import struct

from qemu_volume import ESP, boot, disk


def check(name, kernel, expected, evidence):
    with disk(kernel) as volume:
        log, exported = boot(volume, name, evidence, reject=True)
        assert not exported.exists()
        assert expected in log and b'CITROS: loader failed:' in log
        assert not any(text in log for text in (b'CITROS: ELF [', b'CITROS: kernel\r',
                                                b'CITROS: bootinfo', b'CITROS: panic'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--evidence', type=Path)
    evidence = parser.parse_args().evidence
    image = bytearray((ESP / 'kernel.elf').read_bytes())
    check('missing', None, b'read failed: NOT_FOUND', evidence)
    check('truncated', image[:32], b'rejected: Truncated', evidence)
    phoff = struct.unpack_from('<Q', image, 32)[0]
    assert struct.unpack_from('<I', image, phoff)[0] == 1
    bad_size = image.copy()
    struct.pack_into('<Q', bad_size, phoff + 40, 0)
    check('bad-size', bad_size, b'rejected: FileLargerThanMemory', evidence)
    offset = struct.unpack_from('<Q', image, phoff + 8)[0]
    struct.pack_into('<Q', image, phoff + 8, offset + 1)
    struct.pack_into('<Q', image, phoff + 48, 1)
    check('page-mismatch', image, b'rejected: InvalidLayout', evidence)
