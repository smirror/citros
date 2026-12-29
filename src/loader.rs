use crate::serial;
use citros::KernelImage;
use citros_boot::Region;
use core::ptr::NonNull;
use uefi::boot::{AllocateType, MemoryType, PAGE_SIZE, allocate_pages, free_pages};
use uefi::fs::{self, FileSystem};
use uefi::{Status, cstr16};

fn file_status(error: fs::Error) -> Status {
    match error {
        fs::Error::Io(error) => error.uefi_error.status(),
        _ => Status::INVALID_PARAMETER,
    }
}

pub struct LoadedKernel {
    base: NonNull<u8>,
    pages: usize,
    pub entry: usize,
}

impl LoadedKernel {
    pub fn region(&self) -> Region {
        Region {
            base: self.base.as_ptr().addr(),
            byte_len: self.pages * PAGE_SIZE,
        }
    }
}

impl Drop for LoadedKernel {
    fn drop(&mut self) {
        // SAFETY: only on preparation errors, while boot services are active.
        // On success the handoff consumes this owner without dropping it.
        let _ = unsafe { free_pages(self.base, self.pages) };
    }
}

pub fn load(esp: &mut FileSystem) -> Result<LoadedKernel, Status> {
    let data = esp.read(cstr16!("\\kernel.elf")).map_err(|err| {
        let status = file_status(err);
        serial::print(format_args!(
            "CITROS: kernel.elf read failed: {status:?}\r\n"
        ));
        status
    })?;
    let image = KernelImage::parse(&data).map_err(|err| {
        serial::print(format_args!("CITROS: kernel.elf rejected: {err:?}\r\n"));
        Status::LOAD_ERROR
    })?;
    // One allocation also reserves the padding between segments. Do not fall
    // back to an arbitrary address: this executable cannot be relocated.
    let base = allocate_pages(
        AllocateType::Address(image.base()),
        MemoryType::LOADER_CODE,
        image.pages(),
    )
    .map_err(|err| {
        serial::write(b"CITROS: kernel pages unavailable\r\n");
        err.status()
    })?;
    // SAFETY: the allocation above exclusively owns size() bytes, initially
    // uninitialized. The checked plan never reads from the destination.
    image.load(unsafe { core::slice::from_raw_parts_mut(base.cast().as_ptr(), image.size()) });
    serial::print(format_args!(
        "CITROS: ELF [{:#x},{:#x}) entry={:#x}\r\n",
        image.base(),
        image.base() + image.size() as u64,
        image.entry()
    ));
    Ok(LoadedKernel {
        base,
        pages: image.pages(),
        entry: image.entry() as usize,
    })
}
