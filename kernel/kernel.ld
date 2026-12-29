ENTRY(KernelMain)

SECTIONS {
    /* Identity-mapped at 1 MiB. Keep the entry first, even with LTO. */
    . = 0x100000;
    .text : {
        KEEP(*(.text.KernelMain))
        *(.text .text.*)
    }
    .rodata ALIGN(4096) : { *(.rodata .rodata.*) }
    .data   ALIGN(4096) : { *(.data .data.*) *(.got .got.*) }
    .bss    ALIGN(4096) (NOLOAD) : { *(.bss .bss.*) *(COMMON) }
}
