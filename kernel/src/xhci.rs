//! One qemu-xhci, up to two directly attached boot HID devices, one interrupter.
use crate::platform;
use citros_boot::{BootInfo, serial};
use citros_kernel::hid::{self, Report};
use citros_kernel::{
    Desktop,
    dma::{Arena, Block},
    pci::Address,
    ring::{Ring, Trb},
};
use core::{
    ptr,
    sync::atomic::{Ordering, fence},
};
mod mouse;

type Result<T> = core::result::Result<T, &'static str>;
const DMA_BYTES: usize = 16384;
#[repr(align(4096))]
struct Storage([u32; DMA_BYTES / 4]);
static mut STORAGE: Storage = Storage([0; DMA_BYTES / 4]);

fn reserve(info: &BootInfo) -> Result<Arena> {
    // SAFETY: only called once on the BSP. The linker owns this entire BSS object.
    let ptr = unsafe { ptr::addr_of_mut!(STORAGE.0).cast::<u32>() };
    let start = ptr.addr();
    let end = start + DMA_BYTES;
    let (fb, len) = info.framebuffer.region();
    let k = info.kernel;
    let h = info.handoff;
    // The stack and final memory map are both included in handoff. Use low
    // addresses even when AC64 is available. No IOMMU on the test machine.
    if start < k.base
        || end > k.base + k.byte_len
        || end - 1 > u32::MAX as usize
        || (start < h.base + h.byte_len && h.base < end)
        || (start < fb.addr() + len && fb.addr() < end)
    {
        return Err("DMA overlap");
    }
    serial::print(format_args!(
        "CITROS: dma [{start:#x},{end:#x}) handoff=[{:#x},{:#x}) fb=[{:#x},{:#x})\r\n",
        h.base,
        h.base + h.byte_len,
        fb.addr(),
        fb.addr() + len
    ));
    // SAFETY: permanent, private BSS under the identity map, checked above.
    unsafe { Arena::new(ptr, DMA_BYTES) }.ok_or("DMA address")
}

fn alloc(arena: &mut Arena, bytes: usize) -> Result<Block> {
    arena.allocate(bytes, 64, 4096).ok_or("DMA allocation")
}

#[derive(Clone, Copy)]
struct Registers(usize);
impl Registers {
    fn reg(self, offset: usize) -> *mut u32 {
        assert!(offset < 0x4000 && offset.is_multiple_of(4));
        ptr::without_provenance_mut(self.0 + offset)
    }
    fn read(self, offset: usize) -> u32 {
        // SAFETY: this is the mapped 16 KiB MMIO BAR of qemu-xhci only.
        unsafe { ptr::read_volatile(self.reg(offset)) }
    }
    fn write(self, offset: usize, value: u32) {
        // SAFETY: as above. Register access is serialized on the BSP.
        unsafe { ptr::write_volatile(self.reg(offset), value) }
    }
    fn pointer(self, offset: usize, value: u64) {
        self.write(offset, value as u32);
        self.write(offset + 4, (value >> 32) as u32);
    }
    fn wait(self, offset: usize, mask: u32, value: u32, phase: &'static str) -> Result<()> {
        for _ in 0..200_000 {
            if self.read(offset) & mask == value {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(phase)
    }
}

const SLOTS: usize = 2;
const EVENTS: usize = 64;
struct Controller {
    regs: Registers,
    op: usize,
    intr: usize,
    db: usize,
    commands: Ring<16>,
    events: Ring<EVENTS>,
    dcbaa: Block,
}

impl Controller {
    fn start(address: Address, base: usize, arena: &mut Arena) -> Result<Self> {
        platform::enable_bus_master(address);
        let regs = Registers(base);
        let op = (regs.read(0) & 255) as usize;
        let intr = (regs.read(0x18) & !31) as usize + 32;
        let db = (regs.read(0x14) & !3) as usize;
        if op < 32
            || intr + 32 > 0x4000
            || db + (SLOTS + 1) * 4 > 0x4000
            || (regs.read(4) & 255) < SLOTS as u32
            || regs.read(8) >> 21 & 0x7df != 0
            || regs.read(op + 8) & 1 == 0
        {
            return Err("unsupported xHCI capabilities");
        }
        // QEMU does not require SMI routing. If a legacy support capability
        // exists, request ownership and wait for firmware before touching USBCMD.
        let mut ext = (regs.read(0x10) >> 16) as usize * 4;
        while ext != 0 && ext < 0x4000 {
            let header = regs.read(ext);
            if header & 255 == 1 {
                regs.write(ext, header | 1 << 24);
                regs.wait(ext, 1 << 16, 0, "BIOS ownership")?;
                break;
            }
            let next = (header >> 8 & 255) as usize;
            if next == 0 {
                break;
            }
            ext += next * 4;
        }
        regs.wait(op + 4, 1 << 11, 0, "controller not ready")?;
        regs.write(op, 0);
        regs.wait(op + 4, 1, 1, "halt")?;
        regs.write(op, 2);
        regs.wait(op, 2, 0, "reset")?;
        regs.wait(op + 4, 1 << 11, 0, "ready after reset")?;
        let commands = Ring::new(alloc(arena, 16 * 16)?);
        let events = Ring::new(alloc(arena, EVENTS * 16)?);
        let erst = alloc(arena, 64)?;
        erst.write(0, events.base() as u32);
        erst.write(2, EVENTS as u32);
        let dcbaa = alloc(arena, 64)?;
        regs.write(op + 0x38, SLOTS as u32);
        regs.pointer(op + 0x30, dcbaa.address());
        regs.pointer(op + 0x18, commands.base() | 1);
        regs.write(intr + 8, 1);
        regs.pointer(intr + 0x18, events.base());
        regs.pointer(intr + 0x10, erst.address());
        fence(Ordering::Release);
        regs.write(op, 1);
        regs.wait(op + 4, 1, 0, "run")?;
        Ok(Self {
            regs,
            op,
            intr,
            db,
            commands,
            events,
            dcbaa,
        })
    }

    fn event(&mut self) -> Option<Trb> {
        let event = self.events.pop_event()?;
        self.regs
            .pointer(self.intr + 0x18, self.events.current() | 8);
        Some(event)
    }

    fn completion(&mut self, kind: u32, address: u64) -> Result<Trb> {
        for _ in 0..2_000_000 {
            if let Some(event) = self.event() {
                if event.kind() == 34 {
                    continue;
                } // inspect PORTSC directly
                if event.kind() != kind || event.parameter != address || event.code() != 1 {
                    serial::print(format_args!(
                        "CITROS: event {event:?} expected type={kind} ptr={address:#x}\r\n"
                    ));
                    return Err("unexpected completion");
                }
                return Ok(event);
            }
            core::hint::spin_loop();
        }
        Err("completion timeout")
    }

    fn command(&mut self, trb: Trb) -> Result<Trb> {
        let ptr = self.commands.push(trb);
        fence(Ordering::Release);
        self.regs.write(self.db, 0);
        let event = self.completion(33, ptr)?;
        if trb.slot() != 0 && event.slot() != trb.slot() {
            return Err("command slot");
        }
        Ok(event)
    }
}

pub fn run(
    info: &mut BootInfo,
    desktop: &mut Desktop,
    address: Address,
    base: usize,
) -> Result<()> {
    let mut arena = reserve(info)?;
    let mut hc = Controller::start(address, base, &mut arena)?;
    // Cross both the command link and event segment boundary on real hardware emulation.
    for _ in 0..65 {
        hc.command(Trb::new(23, 0, 0, 0))?;
    }
    serial::print(format_args!(
        "CITROS: xhci noop=65 code=1 dcbaa={:#x} op={:#x}\r\n",
        hc.dcbaa.address(),
        hc.op
    ));
    let mut inputs = hc.enumerate(&mut arena)?;
    if inputs.iter().all(Option::is_none) {
        serial::write(b"CITROS: no mouse; idle\r\n");
        return Ok(());
    }
    let mut pointer = citros_kernel::pointer::Pointer::new(desktop, &mut info.framebuffer);
    let mut keyboard = citros_kernel::keyboard::Keyboard::default();
    let has_keyboard = inputs
        .iter()
        .flatten()
        .any(|input| input.kind == hid::Kind::Keyboard);
    if has_keyboard {
        pointer.enable_keyboard();
    }
    // Keep both paths in the two comparison builds. Dropping MSI code only in
    // the polling baseline would change the ELF reservation and page display.
    let polling = core::hint::black_box(cfg!(feature = "poll"));
    if !polling {
        platform::route_msi(address, crate::interrupts::USB_VECTOR)?;
        hc.regs.write(hc.op + 4, 1 << 3); // clear EINT from control transfers
        hc.regs.write(hc.intr + 4, 0); // no interrupt moderation
        hc.regs.write(hc.intr, 3); // clear pending and enable interrupter 0
        hc.regs.write(hc.op, 1 | 1 << 2); // RS | INTE
    }
    // No interrupt TDs until both devices have finished synchronous enumeration.
    for input in inputs.iter_mut().flatten() {
        input.submit(&hc);
    }
    let mode = if polling { "poll" } else { "irq" };
    if has_keyboard {
        serial::print(format_args!("CITROS: keyboard ready {mode}\r\n"));
    }
    if inputs
        .iter()
        .flatten()
        .any(|input| input.kind == hid::Kind::Mouse)
    {
        let (x, y) = pointer.position();
        serial::print(format_args!("CITROS: mouse ready {mode} x={x} y={y}\r\n"));
    }
    let mut count = 0u64;
    let mut n = 0u64;
    loop {
        if !polling {
            let (seq, merged) = crate::interrupts::wait_usb();
            // Acknowledge xHCI before updating ERDP/EHB. A notification can
            // cover multiple completions; consume all visible TRBs, not just one.
            hc.regs.write(hc.op + 4, 1 << 3);
            hc.regs.write(hc.intr, 3);
            serial::print(format_args!("CITROS: irq seq={seq} merged={merged}\r\n"));
        }
        while let Some(event) = hc.event() {
            let index = event.slot().checked_sub(1).ok_or("missing HID slot")?;
            let input = inputs
                .get_mut(index as usize)
                .and_then(Option::as_mut)
                .ok_or("unexpected HID slot")?;
            let report = input.receive(event)?;
            input.submit(&hc);
            match report {
                mouse::InputReport::Keyboard(report) => {
                    keyboard.update(report, |ch| pointer.type_byte(ch));
                    n += 1;
                    serial::print(format_args!(
                        "CITROS: keyboard n={n} data={report:02x?}\r\n"
                    ));
                }
                mouse::InputReport::Mouse(report) => {
                    pointer.update(report);
                    count += 1;
                    let Report { buttons, dx, dy } = report;
                    let (x, y) = pointer.position();
                    serial::print(format_args!(
                        "CITROS: mouse n={count} dx={dx} dy={dy} buttons={buttons} x={x} y={y}\r\n"
                    ));
                }
            }
        }
        if polling {
            core::hint::spin_loop();
        }
    }
}
