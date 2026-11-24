//! GPU side of the display conversion: uploads a CPU frame's planes as integer textures (exact code
//! values) and runs `to_display_uint.wgsl` or `to_display_float.wgsl` into an RGBA8 texture.
//!
//! Meant to run on the decode thread (D-21): `wgpu::Device` and `wgpu::Queue` can be used from any
//! thread, and the UI only binds the finished texture.

use nitpix_core::{Frame, PixelFormat};

use super::DisplayConversion;

/// The converted frame, ready to draw.
#[derive(Clone, Debug)]
pub struct DisplayTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub conversion: DisplayConversion,
}

pub struct DisplayConverter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    uint: Pipeline,
    float: Pipeline,
    /// Bound to unused plane slots.
    dummy: wgpu::TextureView,
}

struct Pipeline {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

/// Mirrors `Params` in `to_display_uint.wgsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    kind: u32,
    shift_x: u32,
    shift_y: u32,
    msb_shift: u32,
    y_offset: f32,
    y_range: f32,
    c_offset: f32,
    c_range: f32,
    kr: f32,
    kb: f32,
    max_value: f32,
    has_alpha: u32,
}

impl Params {
    fn to_bytes(self) -> [u8; 48] {
        let words = [
            self.kind,
            self.shift_x,
            self.shift_y,
            self.msb_shift,
            self.y_offset.to_bits(),
            self.y_range.to_bits(),
            self.c_offset.to_bits(),
            self.c_range.to_bits(),
            self.kr.to_bits(),
            self.kb.to_bits(),
            self.max_value.to_bits(),
            self.has_alpha,
        ];
        let mut bytes = [0u8; 48];
        for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *chunk = word.to_le_bytes();
        }
        bytes
    }
}

const WORKGROUP: u32 = 8;

impl DisplayConverter {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let uint_entry = |binding| texture_entry(binding, wgpu::TextureSampleType::Uint);
        let uint = Pipeline::new(
            device,
            "to_display_uint",
            include_str!("../../shaders/to_display_uint.wgsl"),
            &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                uint_entry(1),
                uint_entry(2),
                uint_entry(3),
                storage_entry(4),
            ],
        );
        let float = Pipeline::new(
            device,
            "to_display_float",
            include_str!("../../shaders/to_display_float.wgsl"),
            &[texture_entry(0, wgpu::TextureSampleType::Float { filterable: false }), storage_entry(1)],
        );
        let dummy = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("unused plane"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self { device: device.clone(), queue: queue.clone(), uint, float, dummy }
    }

    /// Converts a CPU frame. Returns `None` for frames without CPU planes.
    pub fn convert(&self, frame: &Frame) -> Option<DisplayTexture> {
        let planes = frame.cpu_planes()?;
        let format = frame.format;
        let conversion = DisplayConversion::for_frame(format, &frame.color);
        let output = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("display frame"),
            size: extent(frame.width, frame.height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());

        let uploaded: Vec<wgpu::TextureView> = (0..planes.len())
            .map(|i| self.upload_plane(frame, i).create_view(&wgpu::TextureViewDescriptor::default()))
            .collect();

        let bind_group = if format.is_float() {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("to_display_float"),
                layout: &self.float.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&uploaded[0]) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&output_view) },
                ],
            })
        } else {
            let params = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("to_display params"),
                size: 48,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&params, 0, &params_for(format, &conversion).to_bytes());
            let plane = |i: usize| wgpu::BindingResource::TextureView(uploaded.get(i).unwrap_or(&self.dummy));
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("to_display_uint"),
                layout: &self.uint.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: plane(0) },
                    wgpu::BindGroupEntry { binding: 2, resource: plane(1) },
                    wgpu::BindGroupEntry { binding: 3, resource: plane(2) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&output_view) },
                ],
            })
        };

        let pipeline = if format.is_float() { &self.float } else { &self.uint };
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("to_display") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(frame.width.div_ceil(WORKGROUP), frame.height.div_ceil(WORKGROUP), 1);
        }
        self.queue.submit([encoder.finish()]);
        Some(DisplayTexture { texture: output, view: output_view, conversion })
    }

    /// Uploads plane `i` as an integer (or float) texture with one texel per sample position.
    fn upload_plane(&self, frame: &Frame, i: usize) -> wgpu::Texture {
        let format = frame.format;
        let plane = &frame.cpu_planes().expect("CPU frame")[i];
        let (w, h) = format.plane_size(i, frame.width, frame.height).expect("plane exists");
        let components = format.planes()[i].components;
        let wide = format.sample_bytes() == 2;
        let texture_format = match (format, components, wide) {
            (PixelFormat::Rgba16F, _, _) => wgpu::TextureFormat::Rgba16Float,
            (PixelFormat::Rgba32F, _, _) => wgpu::TextureFormat::Rgba32Float,
            (_, 1, false) => wgpu::TextureFormat::R8Uint,
            (_, 1, true) => wgpu::TextureFormat::R16Uint,
            (_, 2, false) => wgpu::TextureFormat::Rg8Uint,
            (_, 2, true) => wgpu::TextureFormat::Rg16Uint,
            // There are no 3-component formats: RGB is uploaded as RGBA with an opaque alpha.
            (_, _, false) => wgpu::TextureFormat::Rgba8Uint,
            (_, _, true) => wgpu::TextureFormat::Rgba16Uint,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame plane"),
            size: extent(w, h),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: texture_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let (data, bytes_per_row) = if components == 3 {
            (
                rgb_to_rgba(plane.data(), plane.stride(), w as usize, h as usize, wide),
                w * 4 * format.sample_bytes() as u32,
            )
        } else {
            (plane.data().to_vec(), plane.stride() as u32)
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(h) },
            extent(w, h),
        );
        texture
    }
}

impl Pipeline {
    fn new(device: &wgpu::Device, label: &str, source: &str, entries: &[wgpu::BindGroupLayoutEntry]) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline, layout }
    }
}

fn params_for(format: PixelFormat, conversion: &DisplayConversion) -> Params {
    let bits = format.bit_depth().min(16);
    let (kr, kb) = conversion.coefficients();
    let ((y_offset, y_range), (c_offset, c_range)) = conversion.code_ranges(bits);
    let chroma = format.planes().get(1);
    let kind = match format.planes().len() {
        _ if !format.is_yuv() && format.planes()[0].components >= 3 => 3,
        3 => 0,
        2 => 1,
        _ => 2,
    };
    Params {
        kind,
        shift_x: chroma.map_or(0, |c| u32::from(c.shift_x)),
        shift_y: chroma.map_or(0, |c| u32::from(c.shift_y)),
        msb_shift: if format == PixelFormat::P010 { 6 } else { 0 },
        y_offset,
        y_range,
        c_offset,
        c_range,
        kr,
        kb,
        max_value: ((1u32 << bits) - 1) as f32,
        has_alpha: u32::from(format.has_alpha()),
    }
}

/// Repacks RGB rows to RGBA with alpha at the maximum code value. A layout change, not a color
/// conversion.
fn rgb_to_rgba(data: &[u8], stride: usize, width: usize, height: usize, wide: bool) -> Vec<u8> {
    let bytes = if wide { 2 } else { 1 };
    let opaque: &[u8] = if wide { &[0xff, 0xff] } else { &[0xff] };
    let mut out = Vec::with_capacity(width * height * 4 * bytes);
    for y in 0..height {
        let row = &data[y * stride..y * stride + width * 3 * bytes];
        for px in row.chunks_exact(3 * bytes) {
            out.extend_from_slice(px);
            out.extend_from_slice(opaque);
        }
    }
    out
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d { width, height, depth_or_array_layers: 1 }
}

fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba8Unorm,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}
