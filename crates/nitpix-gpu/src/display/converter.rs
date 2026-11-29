//! GPU side of the first conversion step: uploads a CPU frame's planes (exact code values) and
//! runs `to_working.wgsl`, writing linear BT.2020 light and normalized code values.
//!
//! Meant to run on the decode thread (D-21): `wgpu::Device` and `wgpu::Queue` can be used from any
//! thread, and the UI only binds the finished textures.

use std::sync::{Arc, Mutex};

use nitpix_core::{ColorInfo, Frame, PixelFormat, Plane, PlaneLayout};

use super::{DisplayConversion, transfer_code};

/// A converted frame, ready for the view shader.
#[derive(Clone, Debug)]
pub struct DisplayTexture {
    /// Relative linear light in BT.2020 primaries, alpha in `a` (`Rgba16Float`).
    pub working: wgpu::Texture,
    /// View of [`Self::working`].
    pub working_view: wgpu::TextureView,
    /// Normalized code values: Y, U, V (or R, G, B) and alpha (`Rgba16Float`).
    pub codes: wgpu::Texture,
    /// View of [`Self::codes`].
    pub codes_view: wgpu::TextureView,
    /// The conversion that was applied.
    pub conversion: DisplayConversion,
    /// Hands the textures back to the converter's pool once the last clone is dropped.
    _lease: Arc<Lease>,
}

/// The two output textures of one conversion.
#[derive(Clone, Debug)]
struct Outputs {
    working: (wgpu::Texture, wgpu::TextureView),
    codes: (wgpu::Texture, wgpu::TextureView),
}

/// Output textures that are no longer shown, kept for reuse: allocating a fresh pair for every
/// 4K frame costs far more than converting it (fresh memory is zeroed by the kernel).
type Pool = Arc<Mutex<Vec<Outputs>>>;

/// Spare output pairs kept per converter; frames in flight are not counted.
const POOL_SIZE: usize = 4;

#[derive(Debug)]
struct Lease {
    outputs: Option<Outputs>,
    pool: Pool,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // wgpu orders the reuse after any submitted work that still reads the textures.
        if let (Some(outputs), Ok(mut pool)) = (self.outputs.take(), self.pool.lock())
            && pool.len() < POOL_SIZE
        {
            pool.push(outputs);
        }
    }
}

/// The decode-thread half of the display path: uploads or imports frames and converts them to
/// the working space.
#[derive(Debug)]
pub struct DisplayConverter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    dummy_uint: wgpu::TextureView,
    dummy_float: wgpu::TextureView,
    pool: Pool,
}

const WORKGROUP: u32 = 8;
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

impl DisplayConverter {
    /// The converter on `device`.
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let source =
            format!("{}\n{}", include_str!("../../shaders/color.wgsl"), include_str!("../../shaders/to_working.wgsl"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("to_working"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: OUTPUT,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("to_working"),
            entries: &[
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
                texture(1, wgpu::TextureSampleType::Uint),
                texture(2, wgpu::TextureSampleType::Uint),
                texture(3, wgpu::TextureSampleType::Uint),
                texture(4, wgpu::TextureSampleType::Float { filterable: false }),
                storage(5),
                storage(6),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("to_working"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("to_working"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let dummy = |format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("unused plane"),
                    size: extent(1, 1),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            layout,
            dummy_uint: dummy(wgpu::TextureFormat::R8Uint),
            dummy_float: dummy(wgpu::TextureFormat::Rgba16Float),
            pool: Pool::default(),
        }
    }

    /// Converts a frame using the color description `color` (the frame's own tags, or the
    /// user's override, R-16). CPU frames are uploaded; zero-copy DMA-BUF frames are imported
    /// (M3a) and the call waits until the GPU has read them, so the decoder may reuse the
    /// surface afterwards. Returns `None` if the frame can't be read (e.g. a failed import).
    pub fn convert(&self, frame: &Frame, color: ColorInfo) -> Option<DisplayTexture> {
        let format = frame.format;
        let (uploaded, imported): (Vec<wgpu::TextureView>, bool) = match &frame.storage {
            nitpix_core::FrameStorage::Cpu(planes) => (
                planes
                    .iter()
                    .zip(format.planes())
                    .map(|(plane, &layout)| {
                        Some(
                            self.upload_plane(frame, plane, layout)?
                                .create_view(&wgpu::TextureViewDescriptor::default()),
                        )
                    })
                    .collect::<Option<_>>()?,
                false,
            ),
            #[cfg(target_os = "linux")]
            nitpix_core::FrameStorage::HwSurface(handle) => {
                let dmabuf = handle.downcast_ref::<nitpix_core::hw::DmaBufFrame>()?;
                match crate::interop::import_dmabuf(&self.device, dmabuf, format, frame.width, frame.height) {
                    Ok(textures) => (
                        textures.iter().map(|t| t.create_view(&wgpu::TextureViewDescriptor::default())).collect(),
                        true,
                    ),
                    Err(e) => {
                        tracing::warn!("zero-copy import failed: {e}");
                        return None;
                    }
                }
            }
            _ => return None,
        };
        let conversion = DisplayConversion::for_frame(format, color);
        let outputs = self.outputs(frame.width, frame.height);
        let (working, working_view) = outputs.working.clone();
        let (codes, codes_view) = outputs.codes.clone();

        let (uint_planes, float_plane): (Vec<&wgpu::TextureView>, &wgpu::TextureView) = if format.is_float() {
            (vec![&self.dummy_uint; 3], &uploaded[0])
        } else {
            ((0..3).map(|i| uploaded.get(i).unwrap_or(&self.dummy_uint)).collect(), &self.dummy_float)
        };
        let params = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("to_working params"),
            size: PARAMS_SIZE as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&params, 0, &params_bytes(format, conversion));
        let view = wgpu::BindingResource::TextureView;
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("to_working"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: view(uint_planes[0]) },
                wgpu::BindGroupEntry { binding: 2, resource: view(uint_planes[1]) },
                wgpu::BindGroupEntry { binding: 3, resource: view(uint_planes[2]) },
                wgpu::BindGroupEntry { binding: 4, resource: view(float_plane) },
                wgpu::BindGroupEntry { binding: 5, resource: view(&working_view) },
                wgpu::BindGroupEntry { binding: 6, resource: view(&codes_view) },
            ],
        });
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("to_working") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(frame.width.div_ceil(WORKGROUP), frame.height.div_ceil(WORKGROUP), 1);
        }
        let submission = self.queue.submit([encoder.finish()]);
        if imported {
            // The decoder gets the surface back when the caller drops the frame; make sure the GPU
            // has read it by then.
            let wait = wgpu::PollType::Wait { submission_index: Some(submission), timeout: None };
            if let Err(e) = self.device.poll(wait) {
                tracing::warn!("waiting for the zero-copy conversion failed: {e}");
            }
        }
        Some(DisplayTexture {
            working,
            working_view,
            codes,
            codes_view,
            conversion,
            _lease: Arc::new(Lease { outputs: Some(outputs), pool: Arc::clone(&self.pool) }),
        })
    }

    /// A pair of output textures of this size, from the pool if one is free.
    fn outputs(&self, width: u32, height: u32) -> Outputs {
        if let Ok(mut pool) = self.pool.lock() {
            pool.retain(|o| o.working.0.width() == width && o.working.0.height() == height);
            if let Some(outputs) = pool.pop() {
                return outputs;
            }
        }
        let output = |label| {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(width, height),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: OUTPUT,
                usage: wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        };
        Outputs { working: output("working"), codes: output("codes") }
    }

    /// Uploads a plane as an integer (or float) texture with one texel per sample position.
    /// `None` if its rows are too long for a texture copy.
    fn upload_plane(&self, frame: &Frame, plane: &Plane, layout: PlaneLayout) -> Option<wgpu::Texture> {
        let format = frame.format;
        let (w, h) = layout.size(frame.width, frame.height);
        let components = layout.components;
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
                u32::try_from(w as usize * 4 * format.sample_bytes()).ok()?,
            )
        } else {
            (plane.data().to_vec(), u32::try_from(plane.stride()).ok()?)
        };
        self.queue.write_texture(
            texture.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(h) },
            extent(w, h),
        );
        Some(texture)
    }
}

const PARAMS_SIZE: usize = 128;

/// Mirrors `Params` in `to_working.wgsl`.
fn params_bytes(format: PixelFormat, conversion: DisplayConversion) -> [u8; PARAMS_SIZE] {
    let bits = format.bit_depth().min(16);
    let (kr, kb) = conversion.coefficients();
    let ((y_offset, y_range), (c_offset, c_range)) = conversion.code_ranges(bits);
    let chroma = format.planes().get(1);
    let kind: u32 = match format.planes().len() {
        _ if format.is_float() => 4,
        _ if !format.is_yuv() && format.planes()[0].components >= 3 => 3,
        3 => 0,
        2 => 1,
        _ => 2,
    };
    let m = conversion.to_working().0;
    let w = conversion.luminance_weights();
    let mut words: Vec<u32> = vec![
        kind,
        chroma.map_or(0, |c| u32::from(c.shift_x)),
        chroma.map_or(0, |c| u32::from(c.shift_y)),
        if format == PixelFormat::P010 { 6 } else { 0 },
    ];
    words.extend([y_offset, y_range, c_offset, c_range, kr, kb, ((1u32 << bits) - 1) as f32].map(f32::to_bits));
    words.extend([u32::from(format.has_alpha()), transfer_code(conversion.transfer), 0, 0, 0]);
    // mat3x3<f32> is column-major, each column padded to 16 bytes.
    words.extend((0..3).flat_map(|c| [m[0][c], m[1][c], m[2][c], 0.0]).map(f32::to_bits));
    words.extend([w[0], w[1], w[2], 0.0].map(f32::to_bits));
    let mut bytes = [0u8; PARAMS_SIZE];
    for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *chunk = word.to_le_bytes();
    }
    bytes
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

const fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d { width, height, depth_or_array_layers: 1 }
}
