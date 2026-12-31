//! Single CPU, ring 0 only. No privilege transitions or IST switches: all
//! gates use the loader-reserved kernel stack. Tables live in the kernel image.
use citros_boot::serial;
use citros_kernel::notifications::Notifications;

pub const USB_VECTOR: u8 = 64;
static mut PENDING: Notifications<16> = Notifications::empty();
use core::arch::{asm, naked_asm};
use core::mem::size_of;
use core::ptr::addr_of_mut;

#[repr(C, packed)]
struct Table {
    limit: u16,
    base: usize,
}

// Pre-set accessed bits so the CPU need not write to read-only descriptors.
static GDT: [u64; 3] = [0, 0x00af_9b00_0000_ffff, 0x00cf_9300_0000_ffff];
static mut IDT: [u128; 256] = [0; 256];

fn gate(entry: unsafe extern "C" fn()) -> u128 {
    let address = entry as usize as u128;
    (address & 0xffff) | (8 << 16) | (0x8e << 40) | ((address >> 16) << 48)
}

/// # Safety
/// Called once on the boot CPU with interrupts disabled and a valid kernel stack.
pub unsafe fn init() {
    let gdtr = Table {
        limit: (size_of::<[u64; 3]>() - 1) as u16,
        base: GDT.as_ptr().addr(),
    };
    let idtr = Table {
        limit: (size_of::<[u128; 256]>() - 1) as u16,
        base: addr_of_mut!(IDT).addr(),
    };
    // SAFETY: sole writer, before lidt. CS=8, data selectors=16 in our GDT.
    unsafe {
        IDT[3] = gate(breakpoint);
        IDT[6] = gate(invalid_opcode);
        IDT[13] = gate(protection);
        IDT[14] = gate(page_fault);
        IDT[USB_VECTOR as usize] = gate(usb);
        IDT[255] = gate(spurious);
        asm!("lgdt [{g}]", "push 8", "lea rax, [rip + 2f]", "push rax", "retfq",
            "2:", "mov ax, 16", "mov ds, ax", "mov es, ax", "mov ss, ax", "lidt [{i}]",
            g = in(reg) &gdtr, i = in(reg) &idtr, out("rax") _);
    }
}

// Normalize the CPU frame to vector, error, RIP, CS, RFLAGS, RSP, SS.
macro_rules! stub {
    ($name:ident, $vector:literal, $pad:literal) => {
        #[unsafe(naked)]
        unsafe extern "C" fn $name() {
            naked_asm!($pad, concat!("push ", $vector), "jmp {}", sym common);
        }
    };
}
stub!(breakpoint, 3, "push 0");
stub!(invalid_opcode, 6, "push 0");
stub!(protection, 13, "");
stub!(page_fault, 14, "");
stub!(usb, 64, "push 0");
stub!(spurious, 255, "push 0");

/// Single CPU: every queue access is made with IF clear. STI delays interrupt
/// recognition through the following HLT. There is no check-to-sleep gap.
pub fn wait_usb() -> (u64, u64) {
    loop {
        // SAFETY: the interrupt gate also clears IF; no reference spans STI.
        if let Some(item) = unsafe { (*addr_of_mut!(PENDING)).take() } {
            return item;
        }
        // SAFETY: IDT, APIC and device ready; the handler returns via IRETQ.
        unsafe { asm!("sti", "hlt", "cli") };
    }
}

// x86_64-unknown-none: no red zone, soft float. Preserve SysV caller-saved
// registers plus RBX (our saved stack pointer); iretq restores the flags.
#[unsafe(naked)]
unsafe extern "C" fn common() {
    naked_asm!(
        "push rax", "push rcx", "push rdx", "push rsi", "push rdi", "push r8",
        "push r9", "push r10", "push r11", "push rbx", "cld", "mov rbx, rsp",
        "mov rdi, [rbx + 80]", "mov rsi, [rbx + 88]", "mov rdx, [rbx + 96]",
        "and rsp, -16", "call {}", "mov rsp, rbx",
        "pop rbx", "pop r11", "pop r10", "pop r9", "pop r8", "pop rdi", "pop rsi",
        "pop rdx", "pop rcx", "pop rax", "add rsp, 16", "iretq", sym dispatch,
    );
}

extern "sysv64" fn dispatch(vector: u64, error: u64, rip: u64) {
    if vector == USB_VECTOR as u64 {
        // SAFETY: uniprocessor interrupt gate, IF=0, the consumer is asleep.
        unsafe { (*addr_of_mut!(PENDING)).notify() };
        crate::platform::eoi();
        return;
    }
    if vector == 255 {
        return;
    } // APIC spurious interrupts require no EOI.
    let name = match vector {
        3 => "BP",
        6 => "UD",
        13 => "GP",
        14 => "PF",
        _ => "unexpected",
    };
    if vector == 14 {
        let address: usize;
        // SAFETY: at CPL0, before any other diagnostics can obscure CR2.
        unsafe { asm!("mov {}, cr2", out(reg) address, options(nomem, nostack)) };
        serial::print(format_args!("CITROS: cr2={address:#x}\r\n"));
    }
    serial::print(format_args!(
        "CITROS: exception {name} vector={vector} rip={rip:#x} error={error:#x}\r\n"
    ));
    if vector != 3 {
        serial::write(b"CITROS: fatal stop\r\n");
        crate::halt();
    }
}

#[cfg(feature = "page-probe")]
pub fn page_probe() {
    // SAFETY: isolated diagnostic build. PML4[256] is absent. A supervisor
    // read of this canonical address must fault at the 48 8b 00 instruction.
    unsafe {
        asm!("mov rax, [rax]", inout("rax") 0xffff_8000_0000_0000usize => _, options(nostack))
    };
    panic!("unmapped read returned");
}

#[cfg(feature = "fault-probe")]
pub fn probe() {
    // SAFETY: test-only gates were installed by init; int3 returns, ud2 must not.
    unsafe { asm!("int3") };
    serial::write(b"CITROS: breakpoint resumed\r\n");
    unsafe { asm!("ud2") }
}
