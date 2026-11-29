//! Zero-copy export of VAAPI frames as DMA-BUFs (M3a).
//!
//! A decoded VAAPI surface is mapped to `AV_PIX_FMT_DRM_PRIME` (FFmpeg syncs the surface while
//! mapping), and each plane's buffer is handed out as a `DmaBufFrame` that `nitpix-gpu` imports
//! into wgpu. The mapped frame and the surface stay referenced until the importer is done.

use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex};

use nitpix_core::PixelFormat;
use nitpix_core::hw::{DmaBufFrame, DmaBufPlane};
use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;

/// Mirrors `libavutil/hwcontext_drm.h`, which the generated bindings don't include.
const AV_DRM_MAX_PLANES: usize = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct AVDRMObjectDescriptor {
    fd: i32,
    size: usize,
    format_modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AVDRMPlaneDescriptor {
    object_index: i32,
    offset: isize,
    pitch: isize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AVDRMLayerDescriptor {
    format: u32,
    nb_planes: i32,
    planes: [AVDRMPlaneDescriptor; AV_DRM_MAX_PLANES],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AVDRMFrameDescriptor {
    nb_objects: i32,
    objects: [AVDRMObjectDescriptor; AV_DRM_MAX_PLANES],
    nb_layers: i32,
    layers: [AVDRMLayerDescriptor; AV_DRM_MAX_PLANES],
}

/// The software format of a hardware frame's surfaces (NV12, P010, …).
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates these with av_malloc, aligned for any type")]
pub(crate) fn surface_format(frame: &AVFrame) -> Option<ffi::AVPixelFormat> {
    let ctx = frame.hw_frames_ctx;
    if ctx.is_null() {
        return None;
    }
    // SAFETY: a non-null hw_frames_ctx is a valid AVBufferRef.
    let data = unsafe { (*ctx).data };
    // SAFETY: the buffer of a hw_frames_ctx wraps an AVHWFramesContext.
    Some(unsafe { (*data.cast::<ffi::AVHWFramesContext>()).sw_format })
}

/// Holds the surface and its DRM mapping alive.
struct Mapped {
    _drm: AVFrame,
    _surface: AVFrame,
}

/// Maps a VAAPI frame (NV12 or P010) to one DMA-BUF per plane. Returns why if the frame can't
/// be exported as plain single-plane layers (e.g. compressed surfaces with an aux plane, D-10).
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates these with av_malloc, aligned for any type")]
pub(crate) fn export_dmabuf(surface: AVFrame) -> Result<(DmaBufFrame, PixelFormat), String> {
    let format = match surface_format(&surface) {
        Some(ffi::AV_PIX_FMT_NV12) => PixelFormat::Nv12,
        Some(ffi::AV_PIX_FMT_P010LE) => PixelFormat::P010,
        Some(other) => {
            return Err(format!("surface format {} has no zero-copy path", super::convert::pixel_format_name(other)));
        }
        None => return Err("not a hardware frame".into()),
    };
    let mut drm = AVFrame::new();
    // SAFETY: `drm` is a fresh frame we own; setting its format selects the mapping target.
    unsafe { (*drm.as_mut_ptr()).format = ffi::AV_PIX_FMT_DRM_PRIME };
    // SAFETY: av_hwframe_map only reads `surface` and fills `drm`.
    let ret =
        unsafe { ffi::av_hwframe_map(drm.as_mut_ptr(), surface.as_ptr(), super::c_flag(ffi::AV_HWFRAME_MAP_READ)) };
    if ret < 0 {
        return Err(format!("mapping to DRM PRIME failed ({ret})"));
    }
    // SAFETY: after a successful map to DRM_PRIME, data[0] points to an AVDRMFrameDescriptor
    // that lives as long as `drm`.
    let desc = unsafe { *drm.data[0].cast::<AVDRMFrameDescriptor>() };
    let planes = layer_planes(&desc, format)?;
    let keepalive = Arc::new(Mutex::new(Mapped { _drm: drm, _surface: surface }));
    Ok((DmaBufFrame::new(planes, keepalive), format))
}

/// One plane per layer (Y, then interleaved UV), each in a single object.
fn layer_planes(desc: &AVDRMFrameDescriptor, format: PixelFormat) -> Result<Vec<DmaBufPlane>, String> {
    let expected = format.planes().len();
    let layers = usize::try_from(desc.nb_layers).unwrap_or(0);
    if layers != expected {
        return Err(format!("{layers} DRM layers for {format}, expected {expected}"));
    }
    desc.layers[..layers]
        .iter()
        .map(|layer| {
            if layer.nb_planes != 1 {
                return Err(format!("a layer has {} planes (compressed surface?)", layer.nb_planes));
            }
            let plane = layer.planes[0];
            let object = desc
                .objects
                .get(usize::try_from(plane.object_index).unwrap_or(usize::MAX))
                .filter(|_| plane.object_index < desc.nb_objects)
                .ok_or("bad DRM object index")?;
            Ok(DmaBufPlane {
                fd: Arc::new(dup(object.fd)?),
                modifier: object.format_modifier,
                offset: u64::try_from(plane.offset).map_err(|e| format!("plane offset: {e}"))?,
                pitch: u64::try_from(plane.pitch).map_err(|e| format!("plane pitch: {e}"))?,
                fourcc: layer.format,
            })
        })
        .collect()
}

fn dup(fd: i32) -> Result<OwnedFd, String> {
    // SAFETY: the fd belongs to the DRM mapping, which is alive for this call; it's only
    // duplicated here, so ownership stays with FFmpeg.
    unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned().map_err(|e| format!("dup: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_descriptor_layout_matches_the_c_header() {
        // sizeof on x86_64 Linux: object 24, plane 24, layer 8 + 4 * 24 = 104,
        // frame 8 + 4 * 24 + 8 + 4 * 104 = 528.
        assert_eq!(size_of::<AVDRMObjectDescriptor>(), 24);
        assert_eq!(size_of::<AVDRMPlaneDescriptor>(), 24);
        assert_eq!(size_of::<AVDRMLayerDescriptor>(), 104);
        assert_eq!(size_of::<AVDRMFrameDescriptor>(), 528);
    }
}
