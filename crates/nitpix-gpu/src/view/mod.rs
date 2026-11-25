//! Drawing sources into views: `shaders/view.wgsl` and its CPU reference.
//!
//! The view shader turns a frame's linear BT.2020 light (from `crate::display`) into display
//! values: exposure, tone mapping, BT.709 primaries, sRGB encoding (R-15, D-62).
//!
//! A [`ViewLayer`] maps framebuffer pixels to one source's pixels. The app builds one layer per
//! source per view (two for a split view) and draws them with [`ViewRenderer`] inside egui's
//! render pass. NitPix draws images with its own shader rather than egui's, which dithers.

pub mod magma;
pub mod reference;

use nitpix_core::Primaries;

use crate::maps::MetricMap;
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

/// How a difference view shows A − B (R-17, R-43).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffMode {
    /// Per display channel: |ΔR|, |ΔG|, |ΔB| as a color.
    #[default]
    Color,
    /// The largest channel difference through a black–red–yellow–white heat map.
    Heatmap,
    /// Luma of A − B: red where A is brighter, blue where B is.
    Signed,
    /// The largest squared channel difference, as a heat map.
    Squared,
    /// The largest channel difference relative to A, as a heat map.
    Relative,
    /// 1 − SSIM per 8×8 window (R-44), as a heat map; needs a map from `crate::maps`.
    SsimMap,
    /// FLIP per pixel (R-44) in NVIDIA's magma colors; needs a map from `crate::maps`.
    FlipMap,
}

impl DiffMode {
    pub const ALL: [DiffMode; 7] = [
        DiffMode::Heatmap,
        DiffMode::Color,
        DiffMode::Signed,
        DiffMode::Squared,
        DiffMode::Relative,
        DiffMode::SsimMap,
        DiffMode::FlipMap,
    ];

    /// Whether the mode shows a metric map rather than the difference of the two frames.
    pub fn is_map(self) -> bool {
        matches!(self, DiffMode::SsimMap | DiffMode::FlipMap)
    }

    pub fn label(self) -> &'static str {
        match self {
            DiffMode::Color => "Color",
            DiffMode::Heatmap => "Heat map",
            DiffMode::Signed => "Signed",
            DiffMode::Squared => "Squared",
            DiffMode::Relative => "Relative",
            DiffMode::SsimMap => "SSIM map",
            DiffMode::FlipMap => "FLIP map",
        }
    }

    /// The `diff_mode` code in `view.wgsl`.
    pub fn code(self) -> u32 {
        match self {
            DiffMode::Color => 1,
            DiffMode::Heatmap => 2,
            DiffMode::Signed => 3,
            DiffMode::Squared => 4,
            DiffMode::Relative => 5,
            DiffMode::SsimMap => 6,
            DiffMode::FlipMap => 7,
        }
    }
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

const PARAMS_SIZE: usize = 128;

impl ViewLayer {
    /// Mirrors `Params` in `view.wgsl`.
    fn params(&self, srgb_target: bool, map: Option<&MetricMap>) -> [u8; PARAMS_SIZE] {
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
            self.difference.map_or(0, |d| d.mode.code()),
            self.difference.map_or(1.0, |d| d.amplify).to_bits(),
        ]);
        let m = working_to_display().0;
        words.extend((0..3).flat_map(|c| [m[0][c], m[1][c], m[2][c], 0.0]).map(f32::to_bits));
        words.extend([map.map_or(1.0, |m| m.scale), map.map_or(0.5, |m| m.offset), 0.0, 0.0].map(f32::to_bits));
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
    /// Bound when a layer has no metric map.
    dummy_map: wgpu::TextureView,
}

impl ViewRenderer {
    /// `target` is the format of the framebuffer the views are drawn into.
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    include_str!("../../shaders/color.wgsl"),
                    include_str!("../../shaders/magma.wgsl"),
                    include_str!("../../shaders/view.wgsl")
                )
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
                texture_entry(5),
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
        let dummy_map = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no metric map"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self { pipeline, layout, srgb_target: target.is_srgb(), dummy_map }
    }

    /// `working` and `codes` are a frame's textures from `crate::display::DisplayTexture`;
    /// `other` is the second frame of a difference layer, `map` the metric map of a map mode.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        working: &wgpu::TextureView,
        codes: &wgpu::TextureView,
        other: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        map: Option<&MetricMap>,
        layer: &ViewLayer,
    ) -> PreparedLayer {
        let (working_b, codes_b) = other.unwrap_or((working, codes));
        use wgpu::util::DeviceExt;
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("view params"),
            contents: &layer.params(self.srgb_target, map),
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
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(map.map_or(&self.dummy_map, |m| &m.view)),
                },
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
