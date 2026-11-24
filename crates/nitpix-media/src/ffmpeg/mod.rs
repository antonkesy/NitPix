//! Everything that touches FFmpeg directly. Exposes a safe API to the rest of the crate.

pub(crate) mod convert;
pub mod decode;
pub mod demux;
pub(crate) mod probe;
pub mod version;
