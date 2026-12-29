//! Freestanding types shared by the loader and the kernel. No firmware imports.
#![no_std]

mod framebuffer;
pub use framebuffer::{FrameBuffer, FrameError, PixelFormat};

#[cfg(all(target_arch = "x86_64", any(target_os = "uefi", target_os = "none")))]
pub mod serial;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Region {
    pub base: usize,
    pub byte_len: usize,
}

/// Final UEFI descriptors, not an array of packed Rust structs.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryMap {
    pub base: *const u8,
    pub byte_len: usize,
    pub descriptor_size: usize,
    pub descriptor_version: u32,
}

impl MemoryMap {
    pub fn entries(&self) -> usize {
        self.byte_len / self.descriptor_size
    }
}

/// Identity-mapped addresses remain valid across the switch to the kernel stack.
#[repr(C)]
pub struct BootInfo {
    pub framebuffer: FrameBuffer,
    pub memory_map: MemoryMap,
    pub kernel: Region,
    /// Includes the BootInfo page, the stack and all pages backing memory_map.
    pub handoff: Region,
    pub stack: Region,
}

#[cfg(target_arch = "x86_64")]
pub type KernelEntry = extern "sysv64" fn(&'static mut BootInfo) -> !;
