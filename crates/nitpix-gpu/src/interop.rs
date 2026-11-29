//! Hardware frame interop (M3a): importing decoded frames that live on the GPU into wgpu
//! without copying them through the CPU.
//!
//! Linux: VAAPI surfaces exported as DMA-BUFs (`nitpix_core::hw::DmaBufFrame`) are imported per
//! plane through wgpu-hal's Vulkan DMA-BUF import (`VK_EXT_external_memory_dma_buf` +
//! `VK_EXT_image_drm_format_modifier`) as single-plane integer textures (D-09). The display
//! converter samples them exactly like uploaded planes.
//!
//! This is the only module in the crate allowed to use `unsafe` (D-15).

use nitpix_core::PixelFormat;

/// Why a zero-copy import failed.
#[derive(Debug, thiserror::Error)]
pub enum InteropError {
    /// The device can't import DMA-BUFs.
    #[error("the GPU device has no DMA-BUF import (needs Vulkan with VK_EXT_external_memory_dma_buf)")]
    Unsupported,
    /// The format has no zero-copy plane layout.
    #[error("{0} has no zero-copy layout")]
    Format(PixelFormat),
    /// Vulkan refused a plane.
    #[error("importing plane {plane} failed: {message}")]
    Import {
        /// Index of the plane.
        plane: usize,
        /// The driver's message.
        message: String,
    },
}

/// Whether `device` can import DMA-BUFs (requested at device creation, see
/// [`zero_copy_features`]).
#[must_use]
pub fn supports_dmabuf(device: &wgpu::Device) -> bool {
    cfg!(target_os = "linux") && device.features().contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
}

/// The device features to request (if the adapter has them) so zero-copy can work.
#[must_use]
pub fn zero_copy_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF
}

/// The texture format each plane is imported as: exact integer samples, like the copy path.
#[cfg(target_os = "linux")]
const fn plane_format(format: PixelFormat, plane: usize) -> Option<wgpu::TextureFormat> {
    Some(match (format, plane) {
        (PixelFormat::Nv12, 0) => wgpu::TextureFormat::R8Uint,
        (PixelFormat::Nv12, 1) => wgpu::TextureFormat::Rg8Uint,
        (PixelFormat::P010, 0) => wgpu::TextureFormat::R16Uint,
        (PixelFormat::P010, 1) => wgpu::TextureFormat::Rg16Uint,
        _ => return None,
    })
}

/// Imports every plane of a DMA-BUF frame as a texture.
///
/// # Errors
///
/// [`InteropError`] when the device can't import DMA-BUFs, the format has no plane layout, or
/// Vulkan refuses a plane.
#[cfg(target_os = "linux")]
pub fn import_dmabuf(
    device: &wgpu::Device,
    frame: &nitpix_core::hw::DmaBufFrame,
    format: PixelFormat,
    width: u32,
    height: u32,
) -> Result<Vec<wgpu::Texture>, InteropError> {
    use wgpu::hal::api::Vulkan;

    if !supports_dmabuf(device) {
        return Err(InteropError::Unsupported);
    }
    if frame.planes.len() != format.planes().len() {
        return Err(InteropError::Format(format));
    }
    frame
        .planes
        .iter()
        .enumerate()
        .map(|(i, plane)| {
            let texture_format = plane_format(format, i).ok_or(InteropError::Format(format))?;
            let (w, h) = format.plane_size(i, width, height).ok_or(InteropError::Format(format))?;
            let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            let err = |message: String| InteropError::Import { plane: i, message };
            let fd = plane.fd.try_clone().map_err(|e| err(format!("dup: {e}")))?;
            let hal_desc = wgpu::hal::TextureDescriptor {
                label: Some("dma-buf plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: texture_format,
                usage: wgpu::TextureUses::RESOURCE,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: Vec::new(),
            };
            // SAFETY: the raw device is only used for the import below; it is neither destroyed
            // nor changed behind wgpu's back.
            let hal_device = unsafe { device.as_hal::<Vulkan>() }.ok_or_else(|| err("not a Vulkan device".into()))?;
            // SAFETY: the device has VULKAN_EXTERNAL_MEMORY_DMA_BUF (checked above); `fd` is a
            // DMA-BUF holding this plane at `offset` with `pitch` and `modifier`, as exported by
            // the decoder, and the descriptor matches the plane's size and sample format.
            // Vulkan takes ownership of the duplicated fd.
            let hal_texture =
                unsafe { hal_device.texture_from_dmabuf_fd(fd, &hal_desc, plane.modifier, plane.pitch, plane.offset) }
                    .map_err(|e| err(e.to_string()))?;
            let desc = wgpu::TextureDescriptor {
                label: Some("dma-buf plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: texture_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            // SAFETY: `hal_texture` was created on this device's Vulkan backend from `desc`'s
            // size and format, and is only ever read (UNDEFINED initial state is fine: the
            // memory is imported, not initialized by wgpu).
            Ok(unsafe {
                device.create_texture_from_hal::<Vulkan>(hal_texture, &desc, wgpu::TextureUses::UNINITIALIZED)
            })
        })
        .collect()
}
