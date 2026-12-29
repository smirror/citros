//! Loader logic that can be exercised without firmware.
#![no_std]

extern crate alloc;

mod exit;
mod image;
pub use exit::exit_with_retry;
pub use image::{ImageError, KernelImage};
