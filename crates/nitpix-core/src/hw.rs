//! Hardware frames shared between crates without GPU or FFmpeg types (D-05, M3a).

use std::any::Any;
use std::fmt;
use std::os::fd::OwnedFd;
use std::sync::Arc;

/// One plane of a frame exported as a Linux DMA-BUF (e.g. a VAAPI surface mapped to DRM PRIME).
#[derive(Clone, Debug)]
pub struct DmaBufPlane {
    /// The buffer holding the plane. Importers duplicate it; it stays owned here.
    pub fd: Arc<OwnedFd>,
    /// DRM format modifier (tiling) of the buffer.
    pub modifier: u64,
    /// Byte offset of the plane in the buffer.
    pub offset: u64,
    /// Bytes per row.
    pub pitch: u64,
    /// DRM fourcc of the plane's layer (e.g. R8, GR88).
    pub fourcc: u32,
}

/// A decoded frame that lives on the GPU as DMA-BUFs, one per plane (the zero-copy path, M3a).
/// The frame's `format` (NV12 or P010) says how to read the planes.
#[derive(Clone)]
pub struct DmaBufFrame {
    /// The planes, in the format's plane order.
    pub planes: Vec<DmaBufPlane>,
    /// Keeps the decoder's surface alive (and out of its reuse pool) while this exists.
    keepalive: Arc<dyn Any + Send + Sync>,
}

impl DmaBufFrame {
    /// A frame of `planes`, holding `keepalive` until the last clone is dropped.
    pub fn new(planes: Vec<DmaBufPlane>, keepalive: Arc<dyn Any + Send + Sync>) -> Self {
        Self { planes, keepalive }
    }

    /// The object keeping the surface alive, for importers that must hold it until the GPU has
    /// finished reading.
    #[must_use]
    pub fn keepalive(&self) -> Arc<dyn Any + Send + Sync> {
        Arc::clone(&self.keepalive)
    }
}

impl fmt::Debug for DmaBufFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let planes: Vec<String> =
            self.planes.iter().map(|p| format!("mod {:#x} off {} pitch {}", p.modifier, p.offset, p.pitch)).collect();
        f.debug_struct("DmaBufFrame").field("planes", &planes).finish_non_exhaustive()
    }
}
