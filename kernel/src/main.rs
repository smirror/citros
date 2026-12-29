#![no_std]
#![no_main]

use citros_boot::{BootInfo, KernelEntry, serial};
use citros_kernel::Console;
use core::arch::asm;
use core::fmt::Write;
use core::panic::PanicInfo;

mod interrupts;
mod platform;
mod xhci;

const _: KernelEntry = KernelMain;

#[unsafe(no_mangle)]
pub extern "sysv64" fn KernelMain(info: &'static mut BootInfo) -> ! {
    let (width, height) = info.framebuffer.resolution();
    serial::write(b"CITROS: kernel\r\n");
    let entries = info.memory_map.entries();
    if let Some(mut console) = Console::new(&mut info.framebuffer) {
        // Exercise scrolling on every boot: the two early messages roll off.
        writeln!(console, "Boot Services exited").unwrap();
        writeln!(console, "Kernel entry: {:#x}", info.kernel.base).unwrap();
        writeln!(console, " Hello, CitrOS!").unwrap();
        writeln!(console, " Display: {width}x{height}").unwrap();
        writeln!(console, " Memory map: {entries} entries").unwrap();
        writeln!(
            console,
            " Descriptor: {} bytes",
            info.memory_map.descriptor_size
        )
        .unwrap();
        write!(console, " Kernel ready").unwrap();
    }
    serial::print(format_args!(
        "CITROS: bootinfo {width}x{height} entries={} stride={} map={:#x}\r\n",
        info.memory_map.entries(),
        info.memory_map.descriptor_size,
        info.memory_map.base.addr(),
    ));
    // SAFETY: first entry on the BSP, CLI and the dedicated stack are set by the loader.
    unsafe { interrupts::init() };
    serial::write(b"CITROS: idt ready\r\n");
    #[cfg(feature = "fault-probe")]
    interrupts::probe();
    if let Some((address, base)) = platform::controller() {
        if let Err(reason) = xhci::run(info, address, base) {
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
