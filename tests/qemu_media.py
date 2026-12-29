"""Check diagnostic CSV handling on reused, write-protected and full media."""

import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
from shutil import which
import subprocess

from qemu_volume import ESP, boot, disk


def free_bytes(volume):
    mdir = ['mdir'] if which('mdir') else ['mtools', '-c', 'mdir']
    listing = subprocess.check_output([*mdir, '-i', volume, '::'], env=dict(os.environ, LC_ALL='C'))
    return int(re.search(rb'([\d ]+) bytes free', listing)[1].replace(b' ', b''))


def check(evidence):
    image = (ESP / 'kernel.elf').read_bytes()
    with disk(image) as volume:
        log, exported = boot(volume, 'first', evidence)
        data = exported.read_bytes()
        count = int(re.search(rb'CITROS: memmap entries=(\d+)', log)[1])
        assert len(data.splitlines()) - 1 == count > 0
        log, skipped = boot(volume, 'second', evidence)
        assert b'CSV skipped: already exists' in log and not skipped.exists()
        current = subprocess.check_output(['mcopy', '-i', volume, '::/memmap.csv', '-'])
        assert current == data
        print('CSV SHA-256 unchanged after two boots:', sha256(current).hexdigest())

    with disk(image) as volume:
        before = sha256(volume.read_bytes()).digest()
        log, exported = boot(volume, 'readonly', evidence, readonly=True)
        assert b'CSV skipped: WRITE_PROTECTED' in log and not exported.exists()
        assert before == sha256(volume.read_bytes()).digest()

    with disk(image) as volume:
        filler = volume.parent / 'filler'
        with filler.open('wb') as f:
            f.truncate(free_bytes(volume))
        subprocess.run(['mcopy', '-i', volume, filler, '::/filler'], check=True)
        assert free_bytes(volume) == 0
        log, exported = boot(volume, 'full', evidence)
        assert b'CSV skipped: VOLUME_FULL' in log and not exported.exists()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--evidence', type=Path)
    check(parser.parse_args().evidence)
