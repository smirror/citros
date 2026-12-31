//! Configuration mechanism #1. Only the BSP accesses CF8/CFC, with IF clear.
use citros_boot::serial;
use citros_kernel::pci::{self, Address};
use core::arch::asm;

pub fn read(address: Address, offset: u8) -> u32 {
    let value: u32;
    // SAFETY: kernel-only configuration ports, serialized as described above.
    unsafe {
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address.selector(offset), options(nostack));
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nostack));
    }
    value
}

fn write(address: Address, offset: u8, value: u32) {
    // SAFETY: same serialized mechanism as read; no configuration during interrupts.
    unsafe {
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address.selector(offset), options(nostack));
        asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") value, options(nostack));
    }
}

pub fn enable_bus_master(address: Address) {
    // Upper status bits are write-one-to-clear. Disable legacy INTx.
    write(address, 4, (read(address, 4) & 0xffff) | 0x406);
}

pub const APIC: usize = 0xfee0_0000;

fn lapic_write(offset: usize, value: u32) {
    // SAFETY: only used after checking the enabled xAPIC base on this BSP.
    unsafe { core::ptr::write_volatile(core::ptr::without_provenance_mut(APIC + offset), value) }
}

pub fn eoi() {
    lapic_write(0xb0, 0);
}

/// One fixed, physical-destination MSI, routed to the boot CPU. The caller
/// installs the IDT first and keeps IF clear until the device is armed.
pub fn route_msi(address: Address, vector: u8) -> Result<(), &'static str> {
    if read(address, 4) & (1 << 20) == 0 {
        return Err("no PCI capabilities");
    }
    let mut cap = read(address, 0x34) as u8 & !3;
    let mut seen = 0u64;
    let header = loop {
        if !(0x40..=0xf0).contains(&cap) || seen & (1u64 << (cap / 4)) != 0 {
            return Err("no MSI");
        }
        seen |= 1u64 << (cap / 4);
        let h = read(address, cap);
        if h & 255 == 5 {
            break h;
        }
        cap = (h >> 8) as u8 & !3;
    };
    let (lo, hi): (u32, u32);
    // SAFETY: x86-64 QEMU exposes IA32_APIC_BASE to the ring-0 kernel.
    unsafe { asm!("rdmsr", in("ecx") 0x1bu32, out("eax") lo, out("edx") hi, options(nostack)) };
    if hi != 0 || lo & 0xffff_fc00 != APIC as u32 | (1 << 11) {
        return Err("requires xAPIC");
    }
    // SAFETY: emulated PC, standard dual 8259 and checked identity-mapped local APIC.
    let id: u32 = unsafe {
        asm!("out 0x21, al", "out 0xa1, al",in("al") 0xffu8, options(nostack));
        core::ptr::read_volatile(core::ptr::without_provenance::<u32>(APIC + 0x20)) >> 24
    };
    lapic_write(0x320, 1 << 16); // mask inherited timer
    lapic_write(0x350, 1 << 16); // no legacy ExtINT
    lapic_write(0x80, 0);
    lapic_write(0xf0, 0x1ff);
    let disabled = header & !((1 << 16) | (7 << 20));
    write(address, cap, disabled);
    write(address, cap + 4, APIC as u32 | id << 12);
    let data = if header & (1 << 23) != 0 {
        write(address, cap + 8, 0);
        cap + 12
    } else {
        cap + 8
    };
    write(address, data, vector as u32);
    write(address, cap, disabled | 1 << 16);
    if read(address, cap) & (1 << 16) == 0 {
        return Err("MSI enable");
    }
    serial::print(format_args!(
        "CITROS: MSI apic={id} vector={vector} cap={cap:#x}\r\n"
    ));
    Ok(())
}

pub fn controller() -> Option<(Address, usize)> {
    let mut selected = None;
    pci::enumerate(read, |d| {
        let a = d.address;
        serial::print(format_args!(
            "CITROS: pci {}:{}.{} {:04x}:{:04x} class={:06x}\r\n",
            a.bus, a.slot, a.function, d.vendor, d.id, d.class
        ));
        if d.class != 0x0c0330 {
            return;
        }
        let Some(base) = pci::memory_bar(read(a, 0x10), read(a, 0x14)) else {
            return;
        };
        serial::print(format_args!(
            "CITROS: xhci {}:{}.{} bar={base:#x}\r\n",
            a.bus, a.slot, a.function
        ));
        // Only drive the tested qemu-xhci device on the identity-mapped PC.
        if (d.vendor, d.id) == (0x1b36, 0x000d) && selected.is_none() {
            selected = Some((a, base as usize));
        }
    });
    selected
}
