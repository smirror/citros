//! Four-level, supervisor-only identity map of the live ranges. No dependence on
//! the firmware's choice of huge pages, or on the highest PCI BAR fitting in RAM.
use citros_kernel::frames::PAGE;
use core::arch::asm;

const PRESENT_RW: usize = 3;
const DEVICE: usize = (1 << 4) | (1 << 3); // PCD + PWT: PAT index 3 (UC on PC)
const TABLES: usize = 48;
const ENTRIES: usize = PAGE / size_of::<usize>();

#[repr(align(4096))]
struct Tables([[usize; ENTRIES]; TABLES]);

// Part of the kernel PT_LOAD reservation. Page 0 is the new PML4; the rest
// are allocated on demand, one PT per touched 2 MiB, not per physical span.
static mut STORAGE: Tables = Tables([[0; ENTRIES]; TABLES]);

impl Tables {
    fn map(
        &mut self,
        used: &mut usize,
        (start, size): (usize, usize),
        flags: usize,
    ) -> Result<(), &'static str> {
        if size == 0 {
            return Ok(());
        }
        let end = start
            .checked_add(size)
            .filter(|&n| n <= 1 << 47)
            .ok_or("noncanonical range")?;
        let root = self.0.as_ptr().addr();
        for address in (start & !(PAGE - 1)..end).step_by(PAGE) {
            let mut table = 0;
            for shift in [39, 30, 21] {
                let entry = &mut self.0[table][address >> shift & 511];
                if *entry == 0 {
                    if *used == TABLES {
                        return Err("page table pool exhausted");
                    }
                    *entry = (root + *used * PAGE) | PRESENT_RW;
                    *used += 1;
                }
                table = ((*entry & !(PAGE - 1)) - root) / PAGE;
            }
            let leaf = &mut self.0[table][address >> 12 & 511];
            if *leaf != 0 && *leaf != address | flags | PRESENT_RW {
                return Err("RAM overlaps MMIO");
            }
            *leaf = address | flags | PRESENT_RW;
        }
        Ok(())
    }
}

/// # Safety
/// Once on the BSP, interrupts off, in a PC-compatible identity map with the
/// default UC PAT slot. `ram` includes the image (tables/GDT/IDT/DMA), active
/// stack, handoff and heap; `devices` covers every MMIO access after the switch.
pub unsafe fn install(
    ram: &[(usize, usize)],
    devices: &[(usize, usize)],
) -> Result<(), &'static str> {
    let (old, cr4): (usize, usize);
    // SAFETY: CPL0; reject five-level translation before replacing the root.
    unsafe { asm!("mov {}, cr3", "mov {}, cr4", out(reg) old, out(reg) cr4, options(nostack)) };
    if cr4 & (1 << 12) != 0 {
        return Err("LA57 unsupported");
    }
    let storage = &raw mut STORAGE;
    let root = storage.addr();
    // SAFETY: sole writer of these zero-initialized, not-yet-active tables.
    let tables = unsafe { &mut *storage };
    let mut used = 1;
    for &region in ram {
        tables.map(&mut used, region, 0)?;
    }
    for &region in devices {
        tables.map(&mut used, region, DEVICE)?;
    }
    let active: usize;
    // SAFETY: no Rust reference to the pool remains live. Flush inherited
    // global translations too. The asm is a compiler memory barrier.
    unsafe {
        asm!("mov cr4, {flush}", "mov cr3, {new}", "mov cr4, {restore}", "mov {now}, cr3",
            flush = in(reg) cr4 & !(1 << 7), new = in(reg) root,
            restore = in(reg) cr4, now = lateout(reg) active, options(nostack));
    }
    citros_boot::serial::print(format_args!(
        "CITROS: paging old={old:#x} root={root:#x} active={active:#x} tables={used}\r\n"
    ));
    if active != root || old & !(PAGE - 1) == root {
        return Err("CR3 mismatch");
    }
    Ok(())
}
