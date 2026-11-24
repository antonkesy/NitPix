//! Drawing sources into views: `shaders/view.wgsl` and its CPU reference.
//!
//! The view shader turns a frame's linear BT.2020 light (from `crate::display`) into display
//! values: exposure, tone mapping, BT.709 primaries, sRGB encoding (R-15, D-62).
//!
//! A [`ViewLayer`] maps framebuffer pixels to one source's pixels. The app builds one layer per
//! source per view (two for a split view) and draws them with [`ViewRenderer`] inside egui's
//! render pass. NitPix draws images with its own shader rather than egui's, which dithers.

pub mod reference;

use nitpix_core::Primaries;
use nitpix_core::colorimetry::convert_primaries;

/// What a view shows (R-14): the color image, one display channel as gray, alpha, a code-value
/// plane (Y, U, V for YUV sources; R, G, B code values for RGB sources), or computed luma.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Channel {
    #[default]
    Color,
    R,
    G,
    B,
    A,
    Y,
    U,
    V,
    Luma,
}

impl Channel {
    pub const ALL: [Channel; 9] = [
        Channel::Color,
        Channel::R,
        Channel::G,
        Channel::B,
        Channel::A,
        Channel::Y,
        Channel::U,
        Channel::V,
        Channel::Luma,
    ];

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn label(self) -> &'static str {
        match self {
            Channel::Color => "Color",
            Channel::R => "R",
            Channel::G => "G",
            Channel::B => "B",
            Channel::A => "A",
            Channel::Y => "Y",
            Channel::U => "U",
            Channel::V => "V",
            Channel::Luma => "Luma",
        }
    }
}

/// The display step's settings (R-15).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplaySettings {
    pub channel: Channel,
    /// Exposure in stops (EV): linear light is multiplied by 2^ev.
    pub exposure_ev: f32,
    /// Relative peak (1.0 = reference white) tone mapped to display white; `None` turns tone
    /// mapping off.
    pub tone_map_peak: Option<f32>,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self { channel: Channel::Color, exposure_ev: 0.0, tone_map_peak: None }
    }
}

/// BT.2020 working space to the display's BT.709/sRGB primaries.
pub fn working_to_display() -> nitpix_core::colorimetry::Mat3 {
    convert_primaries(Primaries::Bt2020, Primaries::Bt709)
}

/// How a difference view shows |A − B| (R-17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffMode {
    /// Per display channel: |ΔR|, |ΔG|, |ΔB| as a color.
    #[default]
    Color,
    /// The largest channel difference through a black–red–yellow–white heat map.
    Heatmap,
}

/// A layer drawn as the difference to a second source of the same size (R-17): both are shown
/// through the same display settings, and the absolute difference is multiplied by `amplify`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Difference {
    pub mode: DiffMode,
    /// 1 to 256.
    pub amplify: f32,
}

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
    pub display: DisplaySettings,
    /// Draw the difference to the second texture pair instead of the image.
    pub difference: Option<Difference>,
}

/// Zoom (screen pixels per source pixel) at which the pixel grid appears (R-09).
pub const GRID_ZOOM: f32 = 8.0;

const PARAMS_SIZE: usize = 112;

impl ViewLayer {
    /// Mirrors `Params` in `view.wgsl`.
    fn params(&self, srgb_target: bool) -> [u8; PARAMS_SIZE] {
        let clip = self.clip.unwrap_or(HalfPlane { normal: [0.0, 0.0], d: 0.0 });
        let mut words: Vec<u32> = [
            self.offset[0],
            self.offset[1],
            self.src_size[0] as f32,
            self.src_size[1] as f32,
            clip.normal[0],
            clip.normal[1],
            self.scale,
            clip.d,
        ]
        .map(f32::to_bits)
        .to_vec();
        words.extend([
            u32::from(self.clip.is_some()),
            u32::from(self.grid),
            u32::from(srgb_target),
            self.display.channel.code(),
            2f32.powf(self.display.exposure_ev).to_bits(),
            self.display.tone_map_peak.unwrap_or(0.0).to_bits(),
            match self.difference.map(|d| d.mode) {
                None => 0,
                Some(DiffMode::Color) => 1,
                Some(DiffMode::Heatmap) => 2,
            },
            self.difference.map_or(1.0, |d| d.amplify).to_bits(),
        ]);
        let m = working_to_display().0;
        words.extend((0..3).flat_map(|c| [m[0][c], m[1][c], m[2][c], 0.0]).map(f32::to_bits));
        let mut bytes = [0u8; PARAMS_SIZE];
        for (chunk, v) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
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
            source: wgpu::ShaderSource::Wgsl(
                format!("{}\n{}", include_str!("../../shaders/color.wgsl"), include_str!("../../shaders/view.wgsl"))
                    .into(),
            ),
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
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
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

    /// `working` and `codes` are a frame's textures from `crate::display::DisplayTexture`;
    /// `other` is the second frame of a difference layer.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        working: &wgpu::TextureView,
        codes: &wgpu::TextureView,
        other: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        layer: &ViewLayer,
    ) -> PreparedLayer {
        let (working_b, codes_b) = other.unwrap_or((working, codes));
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
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(working) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(codes) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(working_b) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(codes_b) },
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

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
