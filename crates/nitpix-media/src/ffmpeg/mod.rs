//! Everything that touches FFmpeg directly. Exposes a safe API to the rest of the crate.

pub(crate) mod convert;
pub mod decode;
pub mod demux;
#[cfg(target_os = "linux")]
pub(crate) mod hw;
pub mod loader;
pub(crate) mod pair;
pub(crate) mod probe;
pub mod version;
pub mod vmaf;
pub mod xpsnr;

/// An FFmpeg flag constant as the C `int` its fields hold. bindgen types the constants as `u32`
/// on Linux and `i32` on Windows; every flag fits in an `int`.
pub(crate) fn c_flag<T: TryInto<std::ffi::c_int>>(flag: T) -> std::ffi::c_int {
    flag.try_into().unwrap_or(0)
}

/// A size FFmpeg stores as a C `int`, which is never negative for a valid frame or stream.
pub(crate) const fn dim(v: std::ffi::c_int) -> u32 {
    if v < 0 { 0 } else { v.unsigned_abs() }
}
