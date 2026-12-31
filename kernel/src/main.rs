#![no_std]
#![no_main]

extern crate alloc;

use citros_boot::{BootInfo, KernelEntry, serial};
use core::arch::asm;
use core::panic::PanicInfo;

mod interrupts;
mod memory;
mod paging;
mod platform;
mod xhci;

const _: KernelEntry = KernelMain;

#[unsafe(no_mangle)]
pub extern "sysv64" fn KernelMain(info: &'static mut BootInfo) -> ! {
    let (width, height) = info.framebuffer.resolution();
    serial::write(b"CITROS: kernel\r\n");
    serial::print(format_args!(
        "CITROS: bootinfo {width}x{height} entries={} stride={} map={:#x}\r\n",
        info.memory_map.entries(),
        info.memory_map.descriptor_size,
        info.memory_map.base.addr(),
    ));
    // SAFETY: first entry on the BSP, CLI and the dedicated stack are set by the loader.
    unsafe { interrupts::init() };
    serial::write(b"CITROS: idt ready\r\n");
    let controller = platform::controller();
    // SAFETY: The BSP owns the loader's final map and regions with interrupts off.
    // The inherited identity map covers early framebuffer writes. APIC and xHCI
    // MMIO start only after the new page tables are active.
    let mut desktop = match unsafe { memory::start(info, controller.map(|(_, base)| base)) } {
        Ok(desktop) => desktop,
        Err(reason) => {
            serial::print(format_args!("CITROS: memory failed: {reason}\r\n"));
            halt();
        }
    };
    #[cfg(feature = "fault-probe")]
    interrupts::probe();
    #[cfg(feature = "page-probe")]
    interrupts::page_probe();
    if let Some((address, base)) = controller {
        if let Err(reason) = xhci::run(info, &mut desktop, address, base) {
            serial::print(format_args!("CITROS: xhci failed: {reason}\r\n"));
        }
    } else {
        serial::write(b"CITROS: no supported xhci; idle\r\n");
    }
    halt()
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    serial::write(b"CITROS: kernel panic\r\n");
    halt()
}

fn halt() -> ! {
    // SAFETY: permanent stop at CPL 0, not the interruptible input wait.
    unsafe { asm!("cli", "2:", "hlt", "jmp 2b", options(noreturn, nostack)) }
}
