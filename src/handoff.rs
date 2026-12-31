use crate::loader::LoadedKernel;
use citros::exit_with_retry;
use citros_boot::{BootInfo, FrameBuffer, MemoryMap, Region, serial};
use core::{arch::asm, mem::ManuallyDrop};
use uefi::boot::{self, AllocateType, MemoryDescriptor, MemoryType, PAGE_SIZE};
use uefi::mem::memory_map::MemoryMap as _;
use uefi::{Status, table};

const STACK_PAGES: usize = 16;
const MAP_OFFSET: usize = (1 + STACK_PAGES) * PAGE_SIZE;
const _: () = assert!(size_of::<BootInfo>() <= PAGE_SIZE && align_of::<BootInfo>() <= PAGE_SIZE);

/// Only preparation failures can return to efi_main. The first exit attempt
/// is a point of no return, even if firmware rejects the map key.
pub fn launch(kernel: LoadedKernel, framebuffer: FrameBuffer) -> Status {
    // Size hint only. Drop the temporary map before reserving the final buffer.
    let hint = match boot::memory_map(MemoryType::LOADER_DATA) {
        Ok(map) => map.meta().map_size,
        Err(e) => return e.status(),
    };
    let map_pages = hint.div_ceil(PAGE_SIZE) + 1; // slack for allocations splitting regions
    let pages = 1 + STACK_PAGES + map_pages;
    let storage = match boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, pages)
    {
        Ok(p) => p.as_ptr(),
        Err(e) => return e.status(),
    };
    let stack = Region {
        base: storage.addr() + PAGE_SIZE,
        byte_len: STACK_PAGES * PAGE_SIZE,
    };
    let stack_top = stack.base + stack.byte_len;
    let kernel = ManuallyDrop::new(kernel);
    let image = boot::image_handle().as_ptr();
    let table = table::system_table_raw().expect("UEFI system table");
    // SAFETY: still in boot services. Copy only the two function pointers;
    // no firmware references or open protocols survive this transition.
    let (get_map, exit) = unsafe {
        let services = (*table.as_ptr()).boot_services;
        ((*services).get_memory_map, (*services).exit_boot_services)
    };
    // SAFETY: all map pages are within the allocation and page-aligned.
    let buffer = unsafe { storage.add(MAP_OFFSET) };
    // The kernel reads the final map as bytes. Firmware need not fill the
    // padding between descriptor fields or the tail of a larger stride.
    // SAFETY: exclusive ownership of all map pages, before the final GetMemoryMap.
    unsafe { buffer.write_bytes(0, map_pages * PAGE_SIZE) };
    let result = exit_with_retry(
        || {
            let mut len = map_pages * PAGE_SIZE;
            let (mut key, mut stride, mut version) = (0, 0, 0);
            // SAFETY: writable, aligned buffer with its full capacity restored
            // on each attempt. No allocations or logging between map and exit.
            let status =
                unsafe { get_map(&mut len, buffer.cast(), &mut key, &mut stride, &mut version) };
            if status != Status::SUCCESS {
                return Err(status);
            }
            if stride < size_of::<MemoryDescriptor>()
                || len == 0
                || len > map_pages * PAGE_SIZE
                || !len.is_multiple_of(stride)
            {
                return Err(Status::BAD_BUFFER_SIZE);
            }
            Ok((
                key,
                MemoryMap {
                    base: buffer,
                    byte_len: len,
                    descriptor_size: stride,
                    descriptor_version: version,
                },
            ))
        },
        // SAFETY: the image handle is ours and the key belongs to the last
        // successful GetMemoryMap. No other boot service calls intervene.
        |key| unsafe { exit(image, key) },
    );
    let memory_map = match result {
        Ok(map) => map,
        Err(status) => {
            serial::print(format_args!("CITROS: exit failed: {status:?}\r\n"));
            loop {
                core::hint::spin_loop();
            }
        }
    };

    // From here on: no UEFI calls, allocation or deallocation, including Drop.
    // SAFETY: CPL 0. No firmware interrupt handler should run after ownership
    // changes, and the kernel has not installed its own IDT yet.
    unsafe { asm!("cli", options(nostack)) };
    let (width, height) = framebuffer.resolution();
    serial::print(format_args!(
        "CITROS: exited {width}x{height} entries={} stride={} stack=[{:#x},{stack_top:#x})\r\n",
        memory_map.entries(),
        memory_map.descriptor_size,
        stack.base,
    ));
    let info = storage.cast::<BootInfo>();
    // SAFETY: first reserved page is aligned and large enough. The kernel owns
    // this entire allocation and the executable pages for the rest of the boot.
    unsafe {
        info.write(BootInfo {
            framebuffer,
            memory_map,
            kernel: kernel.region(),
            stack,
            handoff: Region {
                base: storage.addr(),
                byte_len: pages * PAGE_SIZE,
            },
        });
        // SysV AMD64: RDI = BootInfo, RSP aligned to 16 before CALL. Keep
        // interrupts off until the kernel installs its own interrupt table.
        asm!(
            "cld", "mov rsp, {top}", "call {entry}", "ud2",
            top = in(reg) stack_top,
            entry = in(reg) kernel.entry,
            in("rdi") info,
            options(noreturn),
        );
    }
}
