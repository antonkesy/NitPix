//! Rendering into an offscreen texture and reading it back to the CPU.

use std::sync::mpsc;

use crate::context::{Error, GpuContext};

/// Clears a `width` × `height` `Rgba8Unorm` texture to `color` and reads it back. Returns tightly
/// packed RGBA8 rows. This is the M0 smoke test and the basis of the golden-image tests.
///
/// # Errors
///
/// [`Error::Poll`] or [`Error::Readback`] when the GPU can't be waited for or the texture can't
/// be read back.
pub fn clear_and_read_back(ctx: &GpuContext, width: u32, height: u32, color: wgpu::Color) -> Result<Vec<u8>, Error> {
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("readback target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("clear") });
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(color), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    }));
    ctx.queue.submit([encoder.finish()]);
    read_rgba8(ctx, &texture)
}

/// Reads an `Rgba8Unorm` texture back as tightly packed RGBA8 rows.
///
/// # Errors
///
/// [`Error::Poll`] or [`Error::Readback`] when the GPU can't be waited for or the texture can't
/// be read back.
pub fn read_rgba8(ctx: &GpuContext, texture: &wgpu::Texture) -> Result<Vec<u8>, Error> {
    read_bytes(ctx, texture, 4)
}

/// Reads an `Rgba16Float` texture back as one `[f32; 4]` per pixel, row by row.
///
/// # Errors
///
/// [`Error::Poll`] or [`Error::Readback`] when the GPU can't be waited for or the texture can't
/// be read back.
pub fn read_rgba16f(ctx: &GpuContext, texture: &wgpu::Texture) -> Result<Vec<[f32; 4]>, Error> {
    let bytes = read_bytes(ctx, texture, 8)?;
    Ok(bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|p| std::array::from_fn(|c| nitpix_core::f16_to_f32(u16::from_le_bytes([p[2 * c], p[2 * c + 1]]))))
        .collect())
}

/// Reads an `R32Float` texture (a metric map) back as one `f32` per texel, row by row.
///
/// # Errors
///
/// [`Error::Poll`] or [`Error::Readback`] when the GPU can't be waited for or the texture can't
/// be read back.
pub fn read_r32f(ctx: &GpuContext, texture: &wgpu::Texture) -> Result<Vec<f32>, Error> {
    let bytes = read_bytes(ctx, texture, 4)?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

fn read_bytes(ctx: &GpuContext, texture: &wgpu::Texture, bytes_per_pixel: u32) -> Result<Vec<u8>, Error> {
    read_texture(&ctx.device, &ctx.queue, texture, bytes_per_pixel)
}

/// Reads a texture back as tightly packed rows of `bytes_per_pixel` (`Rgba8Unorm`: 4,
/// `Rgba16Float`: 8, `R32Float`: 4), with a device and queue instead of a [`GpuContext`]. Waits
/// for the GPU.
///
/// # Errors
///
/// [`Error::Poll`] or [`Error::Readback`] when the GPU can't be waited for or the texture can't
/// be read back.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    bytes_per_pixel: u32,
) -> Result<Vec<u8>, Error> {
    let size = texture.size();
    let (width, height) = (size.width, size.height);
    let row_bytes = width * bytes_per_pixel;
    let padded_row_bytes = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback buffer"),
        size: u64::from(padded_row_bytes) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row_bytes),
                rows_per_image: Some(height),
            },
        },
        size,
    );
    let submission = queue.submit([encoder.finish()]);

    let (tx, rx) = mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        // The receiver only goes away if this function already returned with an error.
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: None })?;
    rx.recv()
        .map_err(|e| Error::Readback(format!("map callback never ran: {e}")))?
        .map_err(|e| Error::Readback(e.to_string()))?;

    let mapped = buffer.get_mapped_range(..).map_err(|e| Error::Readback(e.to_string()))?;
    let mut pixels = Vec::with_capacity((row_bytes * height) as usize);
    for row in mapped.chunks_exact(padded_row_bytes as usize) {
        pixels.extend_from_slice(&row[..row_bytes as usize]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(pixels)
}

/// Maps each buffer after the work submitted so far, waits for the GPU and copies the first
/// `used` bytes of each out.
pub(crate) fn read_buffers(device: &wgpu::Device, buffers: &[(&wgpu::Buffer, u64)]) -> Result<Vec<Vec<u8>>, Error> {
    let (tx, rx) = mpsc::channel();
    for (i, &(buffer, _)) in buffers.iter().enumerate() {
        let tx = tx.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            // The receiver only goes away if this function already returned with an error.
            let _ = tx.send((i, result));
        });
    }
    drop(tx);
    device.poll(wgpu::PollType::wait_indefinitely())?;
    for (i, result) in &rx {
        result.map_err(|e| Error::Readback(format!("buffer {i}: {e}")))?;
    }
    buffers
        .iter()
        .map(|&(buffer, used)| {
            let bytes = buffer.slice(..used).get_mapped_range().map_err(|e| Error::Readback(e.to_string()))?.to_vec();
            buffer.unmap();
            Ok(bytes)
        })
        .collect()
}

/// [`read_buffers`] for one buffer.
pub(crate) fn read_buffer(device: &wgpu::Device, buffer: &wgpu::Buffer, used: u64) -> Result<Vec<u8>, Error> {
    let mut bytes = read_buffers(device, &[(buffer, used)])?;
    Ok(bytes.pop().unwrap_or_default())
}
