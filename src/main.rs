#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use citros_boot::{FrameBuffer, serial};
use core::{fmt::Write, panic::PanicInfo};
use uefi::fs::{self, FileSystem};
use uefi::mem::memory_map::{MemoryMap, MemoryMapMeta, MemoryType};
use uefi::prelude::*;

mod graphics;
mod handoff;
mod loader;

#[entry]
fn efi_main() -> Status {
    serial::write(b"CITROS: loader\r\n");
    let status = match prepare() {
        Ok((kernel, frame)) => handoff::launch(kernel, frame),
        Err(status) => status,
    };
    serial::print(format_args!("CITROS: loader failed: {status:?}\r\n"));
    status
}

fn prepare() -> Result<(loader::LoadedKernel, FrameBuffer), Status> {
    let volume = boot::get_image_file_system(boot::image_handle()).map_err(|e| e.status())?;
    let mut esp = FileSystem::new(volume);
    let meta = save_memory_map(&mut esp)?;
    serial::print(format_args!(
        "CITROS: memmap entries={} descriptor_size={}\r\n",
        meta.entry_count(),
        meta.desc_size
    ));
    let kernel = loader::load(&mut esp)?;
    drop(esp);
    let frame = graphics::draw_samples()?;
    let (width, height) = frame.resolution();
    serial::print(format_args!(
        "CITROS: GOP {width}x{height} stride={} {:?}\r\n",
        frame.stride(),
        frame.format()
    ));
    Ok((kernel, frame))
}

fn save_memory_map(esp: &mut FileSystem) -> Result<MemoryMapMeta, Status> {
    let path = cstr16!("\\memmap.csv");
    if esp.try_exists(path).map_err(file_status)? {
        serial::write(b"CITROS: refusing to overwrite existing memmap.csv\r\n");
        return Err(Status::ACCESS_DENIED);
    }

    // 観察用のスナップショット。CSV 生成とファイル操作でマップが変わるため、
    // ExitBootServices にこのキーを再利用してはいけない。
    let map = boot::memory_map(MemoryType::LOADER_DATA).map_err(|e| e.status())?;
    let mut csv = String::from("type,physical_start,pages,attributes\n");
    // entries() は Rust の構造体サイズではなく UEFI が返した desc_size ずつ進む。
    for entry in map.entries() {
        writeln!(
            csv,
            "{},{:#018x},{},{:#018x}",
            entry.ty.0,
            entry.phys_start,
            entry.page_count,
            entry.att.bits()
        )
        .map_err(|_| Status::OUT_OF_RESOURCES)?;
    }
    esp.write(path, csv.as_bytes()).map_err(file_status)?;
    Ok(map.meta())
}

fn file_status(error: fs::Error) -> Status {
    match error {
        fs::Error::Io(error) => error.uefi_error.status(),
        _ => Status::INVALID_PARAMETER,
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial::write(b"CITROS: panic\r\n");
    loop {
        core::hint::spin_loop();
    }
}
