#!/usr/bin/env bash
# Called only after QEMU exits. Read the unique serial log and FAT for this boot.
set -euo pipefail
work=$1
out=$2
log=$work/serial.log

# Fail closed on missing, duplicate or out-of-order markers, even if a log
# also contains a success line. Require complete CRLF-terminated messages.
if ! awk '
    # OVMF can end with ANSI escapes and no newline before the first marker.
    /CITROS: loader\r$/ { if (state != 0) exit 1; state = 1 }
    /^CITROS: exited / { if (state != 1) exit 1; state = 2 }
    /^CITROS: kernel\r$/ { if (state != 2) exit 1; state = 3 }
    /^CITROS: bootinfo [0-9]+x[0-9]+ entries=[1-9][0-9]* stride=[0-9]+ map=0x[0-9a-f]+\r$/ {
        if (state != 3) exit 1; state = 4
    }
    /^CITROS: (no supported xhci; idle|no mouse; idle|mouse ready (poll|irq) x=[0-9]+ y=[0-9]+)\r$/ {
        if (state != 4) exit 1; state = 5
    }
    /^CITROS: .*(failed:|panic|exception |fatal stop)/ { exit 1 }
    END { if (state != 5) exit 1 }
' "$log"; then
    echo 'Kernel handoff incomplete. CSV not exported.' >&2
    exit 1
fi
if grep -q '^CITROS: CSV skipped: ' "$log"; then
    echo 'Kernel started without a new CSV. Previous host export unchanged.'
    exit 0
fi
entries=$(awk -F '[ =]' '/^CITROS: memmap entries=[0-9]+ / { print $4 }' "$log")
if [[ ! "$entries" =~ ^[1-9][0-9]*$ ]]; then
    echo 'No completed memory map on COM1. CSV not exported.' >&2
    exit 1
fi
mcopy -i "$work/esp.img" ::/memmap.csv "$work/memmap.csv"
if [[ $(awk 'END { print NR - 1 }' "$work/memmap.csv") != "$entries" ]]; then
    echo 'CSV row count differs from the UEFI descriptor count. CSV not exported.' >&2
    exit 1
fi
mv "$work/memmap.csv" "$out/memmap.csv"
echo "Saved $out/memmap.csv"
