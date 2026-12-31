//! One BSP owns the physical map. Nothing here calls into firmware or uses the
//! heap before the complete set of live mappings has survived a CR3 switch.
use crate::{paging, platform};
use alloc::{boxed::Box, vec::Vec};
use citros_boot::{BootInfo, FrameBuffer, serial};
use citros_kernel::{
    Console, Desktop,
    frames::{Frames, PAGE},
    heap::Heap,
};
use core::{fmt::Write, hint::black_box, ptr, slice};

static mut FRAMES: Frames = Frames::new();
#[global_allocator]
static HEAP: Heap = Heap::new();
const HEAP_PAGES: usize = 64;
const HEAP_BYTES: usize = HEAP_PAGES * PAGE;

type Result<T> = core::result::Result<T, &'static str>;

/// # Safety
/// First kernel entry only. The loader's final map and all the supplied regions
/// must be valid and remain owned by the BSP. Interrupts must be disabled.
pub unsafe fn start(info: &mut BootInfo, controller: Option<usize>) -> Result<Desktop> {
    let (fb, len) = info.framebuffer.region();
    let mmio = [
        (fb.addr(), len),
        (platform::APIC, PAGE),
        controller.map_or((0, 0), |bar| (bar, 0x4000)),
    ];
    let kernel = (info.kernel.base, info.kernel.byte_len);
    let handoff = (info.handoff.base, info.handoff.byte_len);
    // All tables, frame/heap metadata and the DMA arena are in the ELF image.
    // The handoff spans BootInfo, the whole stack and final map capacity.
    let reservations = [(0, 1 << 20), kernel, handoff, mmio[0], mmio[1], mmio[2]];
    let map = &info.memory_map;
    if map.descriptor_version != 1 {
        return Err("unknown descriptor version");
    }
    // SAFETY: single entry, final map buffer is disjoint from the static owner.
    let storage = &raw mut FRAMES;
    let frames = unsafe { &mut *storage };
    let bytes = unsafe { slice::from_raw_parts(map.base, map.byte_len) };
    frames.init(bytes, map.descriptor_size, &reservations)?;
    let (candidate, reserved, gaps) = frames.counts();
    serial::print(format_args!(
        "CITROS: pages candidate={candidate} reserved={reserved} unreported={gaps}\r\n"
    ));
    for (base, end, class) in frames.ranges() {
        serial::print(format_args!("CITROS: run {class} [{base:#x},{end:#x})\r\n"));
    }
    for (base, len) in reservations {
        if len != 0 {
            serial::print(format_args!(
                "CITROS: protect [{base:#x},{:#x})\r\n",
                base + len
            ));
        }
    }
    let (width, height) = info.framebuffer.resolution();
    let mut desktop = Desktop::new(&mut info.framebuffer, |x, _, w| {
        FrameBuffer::color_bar(x, w)
    });
    let mut display = Console::new(&mut desktop, &mut info.framebuffer);
    if let Some(console) = display.as_mut() {
        // Exercise scrolling: two early messages roll off the ten-line panel.
        writeln!(console, "Boot Services exited").unwrap();
        writeln!(console, "Kernel entry: {:#x}", kernel.0).unwrap();
        writeln!(console, " Hello, CitrOS!").unwrap();
        writeln!(console, " Display: {width}x{height}").unwrap();
        console.gop_line().unwrap();
        writeln!(console, " Memory map: {} entries", map.entries()).unwrap();
        writeln!(console, " Descriptor: {} bytes", map.descriptor_size).unwrap();
        write!(console, " Runs: ").unwrap();
        for (i, (_, _, label)) in frames.ranges().enumerate() {
            if i == 31 {
                write!(console, "+").unwrap();
                break;
            }
            write!(
                console,
                "{}",
                label.as_bytes()[0].to_ascii_uppercase() as char
            )
            .unwrap();
        }
        writeln!(console, "\n C candidate: {candidate} pages").unwrap();
        writeln!(console, " R reserved: {reserved} pages").unwrap();
        writeln!(console, " U unreported: {gaps} pages").unwrap();
    }
    let first = frames.allocate(HEAP_PAGES).ok_or("no contiguous heap")?;
    // Still just frame numbers: no pointer into the region survives release.
    frames.release(first, HEAP_PAGES)?;
    let heap = frames.allocate(HEAP_PAGES).ok_or("frame reuse failed")?;
    if first != heap || !(0..HEAP_PAGES).all(|i| frames.candidate(heap + i * PAGE)) {
        return Err("invalid frame allocation");
    }
    serial::print(format_args!(
        "CITROS: heap frames [{heap:#x},{:#x}) reused\r\n",
        heap + HEAP_BYTES
    ));
    // SAFETY: checked ownership above; all live RAM and device addresses are
    // identity mapped. The heap allocation is retained for the kernel lifetime.
    unsafe {
        paging::install(&[kernel, handoff, (heap, HEAP_BYTES)], &mmio)?;
        HEAP.init(ptr::with_exposed_provenance_mut(heap), HEAP_BYTES)?;
    }
    exercise_heap()?;
    #[cfg(feature = "heap-probe")]
    probe_exhaustion()?;
    if let Some(console) = display.as_mut() {
        write!(console, " Kernel ready").unwrap();
    }
    Ok(desktop)
}

fn exercise_heap() -> Result<()> {
    let value = black_box(Box::new(0xc17_u64));
    let address = ptr::from_ref(&*value).addr();
    let mut v = Vec::with_capacity(1);
    for i in 0..128u32 {
        v.push(i * i);
    }
    if !v.iter().enumerate().all(|(i, &n)| n == (i * i) as u32) || *value != 0xc17 {
        return Err("heap data changed");
    }
    let used = HEAP.used();
    drop((v, value));
    if HEAP.used() != 0 {
        return Err("heap leak");
    }
    let again = black_box(Box::new(17_u64));
    let reused = ptr::from_ref(&*again).addr();
    if reused != address || *again != 17 {
        return Err("heap reuse");
    }
    drop(again);
    serial::print(format_args!(
        "CITROS: Box={address:#x} Vec=128 used={used} reclaimed={reused:#x} live={}\r\n",
        HEAP.used()
    ));
    Ok(())
}

/// A separate diagnostic ELF, never part of normal boot or the hardware pair.
#[cfg(feature = "heap-probe")]
fn probe_exhaustion() -> Result<()> {
    let mut full = Vec::<u8>::new();
    full.try_reserve_exact(HEAP_BYTES)
        .map_err(|_| "probe fill")?;
    full.resize(HEAP_BYTES, 0);
    for (index, page) in full.as_chunks_mut::<PAGE>().0.iter_mut().enumerate() {
        page[0] = (index + 1) as u8;
    }
    let start = full.as_ptr().addr();
    let mut extra = Vec::<u8>::new();
    if HEAP.used() != HEAP_BYTES
        || extra.try_reserve_exact(1).is_ok()
        || full.try_reserve_exact(1).is_ok()
        || HEAP.used() != HEAP_BYTES
        || !black_box(&full)
            .as_chunks::<PAGE>()
            .0
            .iter()
            .enumerate()
            .all(|(i, page)| page[0] == (i + 1) as u8)
    {
        return Err("probe exhaustion");
    }
    drop(full);
    if HEAP.used() != 0 {
        return Err("probe leak");
    }
    extra
        .try_reserve_exact(HEAP_BYTES)
        .map_err(|_| "probe recovery")?;
    if extra.as_ptr().addr() != start || HEAP.used() != HEAP_BYTES {
        return Err("probe reuse");
    }
    drop(extra);
    serial::print(format_args!(
        "CITROS: heap-probe exhausted={HEAP_BYTES} new=denied grow=denied preserved={HEAP_PAGES} recovered={start:#x} live={}\r\n",
        HEAP.used()
    ));
    Ok(())
}
