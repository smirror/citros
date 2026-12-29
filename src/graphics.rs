use citros_boot::{FrameBuffer, FrameError, PixelFormat};
use uefi::proto::console::gop::GraphicsOutput;
use uefi::{Status, boot};

pub fn draw_samples() -> Result<FrameBuffer, Status> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>().map_err(|e| e.status())?;
    let mut gop =
        boot::open_protocol_exclusive::<GraphicsOutput>(handle).map_err(|e| e.status())?;
    let mode = gop.current_mode_info();
    let (width, height) = mode.resolution();
    // Reject Bitmask and BltOnly before requesting a direct framebuffer.
    let format = PixelFormat::try_from(mode.pixel_format() as u32).map_err(frame_status)?;
    let mut buffer = gop.frame_buffer();
    // SAFETY: GOP supplies the extent for the current mode. The loader never
    // switches modes or uses firmware console output after taking this pointer.
    let mut frame = unsafe {
        FrameBuffer::new(
            buffer.as_mut_ptr(),
            buffer.size(),
            width,
            height,
            mode.stride(),
            format,
        )
    }
    .map_err(frame_status)?;
    let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
    for y in 0..height {
        for x in 0..width {
            frame
                .put(x, y, colors[x * 3 / width])
                .map_err(frame_status)?;
        }
    }
    Ok(frame)
}

fn frame_status(error: FrameError) -> Status {
    match error {
        FrameError::UnsupportedFormat => Status::UNSUPPORTED,
        FrameError::InvalidGeometry | FrameError::OutOfBounds => Status::BAD_BUFFER_SIZE,
    }
}
