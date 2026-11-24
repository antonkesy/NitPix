//! Drawing sources into views: `shaders/view.wgsl` and its CPU reference.
//!
//! A [`ViewLayer`] maps framebuffer pixels to one source's pixels. The app builds one layer per
//! source per view (two for a split view) and draws them with [`ViewRenderer`] inside egui's
//! render pass. NitPix draws images with its own shader rather than egui's, which dithers.

pub mod reference;

/// A half-plane in framebuffer pixels: points with `dot(normal, p) >= d` are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfPlane {
    pub normal: [f32; 2],
    pub d: f32,
}

impl HalfPlane {
    pub fn contains(&self, p: [f32; 2]) -> bool {
        self.normal[0] * p[0] + self.normal[1] * p[1] >= self.d
    }
}

/// How one source is drawn: `source = framebuffer_pixel * scale + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewLayer {
    /// Source pixels per framebuffer pixel. Above 1 the area filter is used.
    pub scale: f32,
    /// Source position of framebuffer pixel (0, 0)'s corner.
    pub offset: [f32; 2],
    pub src_size: [u32; 2],
    pub clip: Option<HalfPlane>,
    /// Draw the pixel grid (R-09); the caller turns it on at >= 8x zoom.
    pub grid: bool,
}

/// Zoom (screen pixels per source pixel) at which the pixel grid appears (R-09).
pub const GRID_ZOOM: f32 = 8.0;

impl ViewLayer {
    fn params(&self, srgb_target: bool) -> [u8; 48] {
        let clip = self.clip.unwrap_or(HalfPlane { normal: [0.0, 0.0], d: 0.0 });
        let floats = [
            self.offset[0],
            self.offset[1],
            self.src_size[0] as f32,
            self.src_size[1] as f32,
            clip.normal[0],
            clip.normal[1],
            self.scale,
            clip.d,
        ];
        let words = [u32::from(self.clip.is_some()), u32::from(self.grid), u32::from(srgb_target), 0];
        let mut bytes = [0u8; 48];
        for (chunk, v) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(floats.map(f32::to_bits).into_iter().chain(words))
        {
            *chunk = v.to_le_bytes();
        }
        bytes
    }
}

/// A layer ready to draw: its uniforms and texture bound.
pub struct PreparedLayer {
    bind_group: wgpu::BindGroup,
}

pub struct ViewRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb_target: bool,
}

impl ViewRenderer {
    /// `target` is the format of the framebuffer the views are drawn into.
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../../shaders/view.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("view"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("view"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("view"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout, srgb_target: target.is_srgb() }
    }

    pub fn prepare(&self, device: &wgpu::Device, texture: &wgpu::TextureView, layer: &ViewLayer) -> PreparedLayer {
        use wgpu::util::DeviceExt;
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("view params"),
            contents: &layer.params(self.srgb_target),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(texture) },
            ],
        });
        PreparedLayer { bind_group }
    }

    /// Draws a prepared layer into the current viewport of `pass`.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, layer: &PreparedLayer) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &layer.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
