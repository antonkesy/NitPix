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
