#![no_std]
#![no_main]

use citros_boot::{BootInfo, KernelEntry, serial};
use core::arch::asm;
use core::panic::PanicInfo;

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
    halt()
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    serial::write(b"CITROS: kernel panic\r\n");
    halt()
}

fn halt() -> ! {
    // SAFETY: the kernel runs at CPL 0. There is no kernel interrupt table yet.
    unsafe { asm!("cli", "2:", "hlt", "jmp 2b", options(noreturn, nostack)) }
}
