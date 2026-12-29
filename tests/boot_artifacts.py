"""Check the two different x86_64 executable formats staged by build.sh."""

import os
from pathlib import Path
from struct import Struct, unpack_from


def check_loader(image):
    # PE signature, AMD64 COFF machine, PE32+ magic and EFI application subsystem.
    assert image[:2] == b"MZ"
    (pe,) = unpack_from("<I", image, 0x3C)
    assert unpack_from("<4sH", image, pe) == (b"PE\0\0", 0x8664)
    optional = pe + 24
    assert unpack_from("<H", image, optional) == (0x20B,)
    assert unpack_from("<H", image, optional + 68) == (10,)
    print("BOOTX64.EFI: AMD64 PE32+ EFI application")


def check_kernel(image):
    # ELF64 little-endian ET_EXEC, EM_X86_64. Use program headers, not sections.
    assert image[:7] == b"\x7fELF\x02\x01\x01"
    kind, machine, _, entry, phoff = unpack_from("<HHIQQ", image, 16)
    assert (kind, machine, entry) == (2, 62, 0x100000)
    stride, count = unpack_from("<HH", image, 54)
    phdr = Struct("<IIQQQQQQ")
    assert stride == phdr.size and phoff + stride * count <= len(image)
    loads = []
    executable = []
    for i in range(count):
        tag, flags, offset, vaddr, paddr, filesz, memsz, _ = phdr.unpack_from(image, phoff + i * stride)
        assert tag not in (2, 3), "the loader supports neither PT_DYNAMIC nor PT_INTERP"
        if tag != 1:  # PT_LOAD
            continue
        assert paddr == vaddr and filesz <= memsz and offset + filesz <= len(image)
        assert vaddr % 4096 == offset % 4096, "PT_LOAD page offsets differ"
        loads.append(range(vaddr, vaddr + memsz))
        if flags & 1:  # PF_X, not zero-filled BSS
            executable.append(range(vaddr, vaddr + filesz))
    assert any(entry in code for code in executable), "entry outside executable PT_LOAD bytes"
    print(f"kernel.elf: x86_64 ET_EXEC, entry {entry:#x} in executable PT_LOAD")
    first = min(region.start for region in loads) & ~4095
    end = (max(region.stop for region in loads) + 4095) & ~4095
    return (first, end, entry), executable


if __name__ == "__main__":
    esp = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "esp"
    check_loader((esp / "EFI/BOOT/BOOTX64.EFI").read_bytes())
    check_kernel((esp / "kernel.elf").read_bytes())
