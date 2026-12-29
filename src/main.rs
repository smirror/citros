#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use citros_boot::{FrameBuffer, serial};
use core::{fmt::Write, panic::PanicInfo};
use uefi::fs::FileSystem;
use uefi::mem::memory_map::{MemoryMap, MemoryMapMeta, MemoryType};
use uefi::prelude::*;
use uefi::proto::media::file::{File, FileAttribute, FileMode};
use uefi::proto::media::fs::SimpleFileSystem;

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
    let mut volume = boot::get_image_file_system(boot::image_handle()).map_err(|e| e.status())?;
    // Diagnostic output is optional. Loading the ELF and taking the final map are not.
    match save_memory_map(&mut volume) {
        Ok(Some(meta)) => serial::print(format_args!(
            "CITROS: memmap entries={} descriptor_size={}\r\n",
            meta.entry_count(),
            meta.desc_size
        )),
        Ok(None) => serial::write(b"CITROS: CSV skipped: already exists\r\n"),
        Err(status) => serial::print(format_args!("CITROS: CSV skipped: {status:?}\r\n")),
    }
    let mut esp = FileSystem::new(volume);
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

fn save_memory_map(volume: &mut SimpleFileSystem) -> Result<Option<MemoryMapMeta>, Status> {
    let path = cstr16!("\\memmap.csv");
    let mut root = volume.open_volume().map_err(|e| e.status())?;
    // FileSystem::write deletes existing files. Never request deletion, and
    // only attempt creation on an explicit NOT_FOUND from this boot volume.
    match root.open(path, FileMode::Read, FileAttribute::empty()) {
        Ok(_) => return Ok(None),
        Err(e) if e.status() == Status::NOT_FOUND => (),
        Err(e) => return Err(e.status()),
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
    let mut file = root
        .open(path, FileMode::CreateReadWrite, FileAttribute::empty())
        .map_err(|e| e.status())?
        .into_regular_file()
        .ok_or(Status::UNSUPPORTED)?;
    file.write(csv.as_bytes()).map_err(|e| e.status())?;
    file.flush().map_err(|e| e.status())?;
    Ok(Some(map.meta()))
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial::write(b"CITROS: panic\r\n");
    loop {
        core::hint::spin_loop();
    }
}
