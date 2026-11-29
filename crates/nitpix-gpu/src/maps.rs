//! Per-pixel metric maps (R-44): SSIM per 8×8 window and FLIP per pixel as `R32Float` textures,
//! for the difference view.

use wgpu::util::DeviceExt;

/// A metric map. Map texel (i, j) belongs to source position `(i, j) · scale + offset`.
#[derive(Clone, Debug)]
pub struct MetricMap {
    /// The map, one `R32Float` texel per value.
    pub texture: wgpu::Texture,
    /// View of [`Self::texture`].
    pub view: wgpu::TextureView,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Source pixels per map texel.
    pub scale: f32,
    /// Source position of texel 0's center.
    pub offset: f32,
}

/// Packs f32 buffers into map textures.
#[derive(Debug)]
pub(crate) struct MapPacker {
    device: wgpu::Device,
    pipeline: wgpu::ComputePipeline,
}

impl MapPacker {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("map texture"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/map_texture.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("map texture"),
            layout: None,
            module: &module,
            entry_point: Some("pack"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self { device: device.clone(), pipeline }
    }

    /// Records copying the first `w × h` values of `values` into a new map texture.
    pub(crate) fn pack(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        values: &wgpu::Buffer,
        (w, h): (u32, u32),
        scale: f32,
        offset: f32,
    ) -> MetricMap {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("metric map"),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let params: Vec<u8> = [w, h, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map params"),
            contents: &params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map texture"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: values.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&view) },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(w.div_ceil(16).max(1), h.div_ceil(16).max(1), 1);
        }
        MetricMap { texture, view, width: w, height: h, scale, offset }
    }
}
