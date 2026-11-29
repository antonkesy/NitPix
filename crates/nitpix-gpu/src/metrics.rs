//! Metric kernels (R-18): PSNR, SSIM and MS-SSIM on the GPU, checked against the CPU references in
//! `nitpix-metrics`.
//!
//! Components are uploaded once per frame ([`MetricKernels::upload`]) and shared by every
//! metric. Each kernel reduces to one partial result per workgroup; the CPU adds those up in 64
//! bits.

use std::sync::{Arc, Mutex};

use nitpix_metrics::ms_ssim::{self, SCALES};
use nitpix_metrics::{
    Component, MetricError, Psnr, Ssim, check_pair, psnr::ComponentMse, ssim::ComponentSsim, weights,
};
use wgpu::util::DeviceExt;

use crate::context::Error;
use crate::maps::{MapPacker, MetricMap};
use crate::readback::{read_buffer, read_buffers};
use crate::scratch::Scratch;

/// Why a GPU metric failed.
#[derive(Debug, thiserror::Error)]
pub enum GpuMetricError {
    /// The frames can't be compared with this metric.
    #[error(transparent)]
    Metric(#[from] MetricError),
    /// The results couldn't be read back.
    #[error(transparent)]
    Gpu(#[from] Error),
}

/// A frame's components on the GPU.
#[derive(Debug)]
pub struct GpuComponents {
    /// The components without their samples (names, sizes, bit depths).
    info: Vec<Component>,
    buffers: Vec<wgpu::Buffer>,
    pool: Pool,
}

/// Upload buffers no longer in use, kept for the next frame.
type Pool = Arc<Mutex<Vec<wgpu::Buffer>>>;

/// Spare upload buffers kept per [`MetricKernels`]: two frames of three components, twice.
const POOL_SIZE: usize = 12;

impl Drop for GpuComponents {
    fn drop(&mut self) {
        if let Ok(mut pool) = self.pool.lock() {
            for b in self.buffers.drain(..) {
                if pool.len() < POOL_SIZE {
                    pool.push(b);
                }
            }
        }
    }
}

/// The PSNR, SSIM and MS-SSIM kernels and their buffers.
#[derive(Debug)]
pub struct MetricKernels {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    psnr: wgpu::ComputePipeline,
    ssim: wgpu::ComputePipeline,
    ssim_map: wgpu::ComputePipeline,
    packer: MapPacker,
    ms_ssim: [wgpu::ComputePipeline; 4],
    scratch: Scratch,
    pool: Pool,
}

/// The MS-SSIM kernels, in the order of [`MetricKernels::ms_ssim`]'s fields.
const TO_FLOAT: usize = 0;
const DECIMATE: usize = 1;
const HORIZONTAL: usize = 2;
const VERTICAL: usize = 3;

const PSNR_SAMPLES_PER_GROUP: u32 = 256 * 16;
const SSIM_GROUP: u32 = 16;

impl MetricKernels {
    /// Builds the kernels on `device`.
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("metric"),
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
                storage(1, true),
                storage(2, true),
                storage(3, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("metric"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline_entry = |label, source: &str, entry| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let pipeline = |label, source| pipeline_entry(label, source, "main");
        let ms_ssim_pipeline = |label, kernel: &str, entry| {
            let source = format!("{}\n{kernel}", include_str!("../shaders/ms_ssim.wgsl"));
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        Self {
            device: device.clone(),
            queue: queue.clone(),
            ms_ssim: [
                ms_ssim_pipeline("ms_ssim to_float", include_str!("../shaders/ms_ssim_to_float.wgsl"), "to_float"),
                ms_ssim_pipeline("ms_ssim decimate", include_str!("../shaders/ms_ssim_decimate.wgsl"), "decimate"),
                ms_ssim_pipeline(
                    "ms_ssim horizontal",
                    include_str!("../shaders/ms_ssim_horizontal.wgsl"),
                    "horizontal",
                ),
                ms_ssim_pipeline("ms_ssim vertical", include_str!("../shaders/ms_ssim_vertical.wgsl"), "vertical"),
            ],
            scratch: Scratch::new(device),
            pool: Pool::default(),
            psnr: pipeline("psnr", include_str!("../shaders/psnr.wgsl")),
            ssim: pipeline("ssim", include_str!("../shaders/ssim.wgsl")),
            ssim_map: pipeline_entry("ssim map", include_str!("../shaders/ssim.wgsl"), "map"),
            packer: MapPacker::new(device),
            layout,
        }
    }

    /// Uploads a frame's components (two 16-bit samples per 32-bit word).
    pub fn upload(&self, components: &[Component]) -> GpuComponents {
        let buffers = components
            .iter()
            .map(|c| {
                let mut bytes: Vec<u8> = c.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                bytes.resize(bytes.len().next_multiple_of(4).max(4), 0);
                let size = bytes.len() as u64;
                let pooled = self.pool.lock().ok().and_then(|mut pool| {
                    let i = pool.iter().position(|b| b.size() == size)?;
                    Some(pool.swap_remove(i))
                });
                let buffer = pooled.unwrap_or_else(|| {
                    self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(c.name),
                        size,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                });
                self.queue.write_buffer(&buffer, 0, &bytes);
                buffer
            })
            .collect();
        let info = components.iter().map(|c| Component { samples: Vec::new(), ..c.clone() }).collect();
        GpuComponents { info, buffers, pool: Arc::clone(&self.pool) }
    }

    /// PSNR statistics, exactly as [`Psnr::compute`] gives them.
    ///
    /// # Errors
    ///
    /// [`GpuMetricError::Metric`] as [`Psnr::compute`], [`GpuMetricError::Gpu`] when the results
    /// can't be read back.
    pub fn psnr(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<Psnr, GpuMetricError> {
        check_pair(&reference.info, &distorted.info)?;
        let runs: Vec<(u32, u32)> = reference
            .info
            .iter()
            .map(|c| {
                let count = c.width * c.height;
                (count, count.div_ceil(PSNR_SAMPLES_PER_GROUP))
            })
            .collect();
        let partials = self.run(&self.psnr, reference, distorted, 8, |i| {
            let (count, groups) = runs[i];
            (params([count, 0, 0, 0]), (groups, 1), groups)
        })?;
        let components = reference
            .info
            .iter()
            .zip(partials)
            .zip(weights(&reference.info))
            .map(|((c, words), weight)| {
                let sse: u64 = words.as_chunks::<8>().0.iter().map(|w| u64::from_le_bytes(*w)).sum();
                ComponentMse { name: c.name, mse: sse as f64 / f64::from(c.width * c.height), max: c.max, weight }
            })
            .collect();
        Ok(Psnr { components })
    }

    /// SSIM per component, as [`Ssim::compute`] gives it (within f32 precision per window).
    ///
    /// # Errors
    ///
    /// [`GpuMetricError::Metric`] as [`Ssim::compute`], [`GpuMetricError::Gpu`] when the results
    /// can't be read back.
    pub fn ssim(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<Ssim, GpuMetricError> {
        check_pair(&reference.info, &distorted.info)?;
        let windows: Vec<(u32, u32)> = reference
            .info
            .iter()
            .map(|c| ((c.width / 4).saturating_sub(1), (c.height / 4).saturating_sub(1)))
            .collect();
        let partials = self.run(&self.ssim, reference, distorted, 4, |i| {
            let c = &reference.info[i];
            let (wx, wy) = windows[i];
            let groups = (wx.div_ceil(SSIM_GROUP).max(1), wy.div_ceil(SSIM_GROUP).max(1));
            let (c1, c2) = ssim_constants(c.max);
            let mut p = params([c.width, wx, wy, groups.0]);
            p[16..20].copy_from_slice(&c1.to_le_bytes());
            p[20..24].copy_from_slice(&c2.to_le_bytes());
            (p, groups, groups.0 * groups.1)
        })?;
        let components = reference
            .info
            .iter()
            .zip(partials)
            .zip(weights(&reference.info))
            .enumerate()
            .map(|(i, ((c, bytes), weight))| {
                let (wx, wy) = windows[i];
                let total: f64 = bytes.as_chunks::<4>().0.iter().map(|w| f64::from(f32::from_le_bytes(*w))).sum();
                let ssim = if wx == 0 || wy == 0 { f64::NAN } else { total / (f64::from(wx) * f64::from(wy)) };
                ComponentSsim { name: c.name, ssim, weight }
            })
            .collect();
        Ok(Ssim { components })
    }

    /// The SSIM map of the first component (Y, or R for RGB), one texel per 8×8 window on the
    /// 4-sample grid (R-44). Submitted; nothing waits for it.
    ///
    /// # Errors
    ///
    /// As [`check_pair`], plus [`MetricError::TooSmall`] below one 8×8 window.
    pub fn ssim_map(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<MetricMap, MetricError> {
        check_pair(&reference.info, &distorted.info)?;
        let c = &reference.info[0];
        let (wx, wy) = ((c.width / 4).saturating_sub(1), (c.height / 4).saturating_sub(1));
        if wx == 0 || wy == 0 {
            return Err(MetricError::TooSmall(8, 8));
        }
        let values = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssim map"),
            size: u64::from(wx * wy) * 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let (c1, c2) = ssim_constants(c.max);
        let mut p = params([c.width, wx, wy, 0]);
        p[16..20].copy_from_slice(&c1.to_le_bytes());
        p[20..24].copy_from_slice(&c2.to_le_bytes());
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ssim map params"),
            contents: &p,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssim map"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: reference.buffers[0].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: distorted.buffers[0].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: values.as_entire_binding() },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.ssim_map);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(wx.div_ceil(SSIM_GROUP), wy.div_ceil(SSIM_GROUP), 1);
        }
        // Window (i, j) covers source pixels 4i..4i+8: its center is at 4i + 4.
        let map = self.packer.pack(&mut encoder, &values, (wx, wy), 4.0, 4.0);
        self.queue.submit([encoder.finish()]);
        Ok(map)
    }

    /// MS-SSIM of the luma components, as [`nitpix_metrics::ms_ssim()`] gives it (within f32
    /// precision).
    ///
    /// # Errors
    ///
    /// [`GpuMetricError::Metric`] as [`ms_ssim::check`], [`GpuMetricError::Gpu`] when the results
    /// can't be read back.
    pub fn ms_ssim(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<f64, GpuMetricError> {
        ms_ssim::check(&reference.info, &distorted.info)?;
        let luma = &reference.info[0];
        let divisor = ms_ssim::scale_divisor(luma.max);
        let mut sizes = vec![(luma.width, luma.height)];
        let (mut w, mut h) = (luma.width, luma.height);
        for _ in 1..SCALES {
            (w, h) = (w / 2 + (w & 1), h / 2 + (h & 1));
            sizes.push((w, h));
        }
        let mut scratch = self.scratch.lock();
        let mut images: Vec<[wgpu::Buffer; 2]> = Vec::new();
        for (i, (w, h)) in sizes.iter().enumerate() {
            let bytes = u64::from(w * h * 4);
            images.push([scratch.storage("ms_ssim ref", i, bytes), scratch.storage("ms_ssim dist", i, bytes)]);
        }
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ms_ssim") });

        let (w, h) = sizes[0];
        for (side, source) in [&reference.buffers[0], &distorted.buffers[0]].into_iter().enumerate() {
            let p = ms_ssim_params([w, h, 0, 0], divisor, 0);
            self.dispatch(&mut encoder, TO_FLOAT, &p, &[source, &images[0][side]], ((w * h).div_ceil(256), 1));
        }
        for i in 1..SCALES {
            let ((w, h), (sw, sh)) = (sizes[i - 1], sizes[i]);
            for pair in images[i - 1].iter().zip(&images[i]) {
                let p = ms_ssim_params([w, h, sw, sh], 1.0, 0);
                let groups = (sw.div_ceil(16), sh.div_ceil(16));
                let buffers: [&wgpu::Buffer; 2] = pair.into();
                self.dispatch(&mut encoder, DECIMATE, &p, &buffers, groups);
            }
        }
        // Per scale: valid region, workgroups and the offset of its partials in the readback.
        let mut layout = Vec::new();
        let mut offset = 0u64;
        for &(w, h) in &sizes {
            let (ow, oh) = (w - 10, h - 10);
            let groups = (ow.div_ceil(16), oh.div_ceil(16));
            layout.push((ow, oh, groups, offset));
            offset += u64::from(groups.0 * groups.1) * 16;
        }
        let readback = scratch.readback("ms_ssim readback", 0, offset);
        for (i, &(w, h)) in sizes.iter().enumerate() {
            let (ow, oh, groups, at) = layout[i];
            let rows4 = scratch.storage("ms_ssim rows4", i, u64::from(ow * h * 16));
            let rows1 = scratch.storage("ms_ssim rows1", i, u64::from(ow * h * 4));
            let p = ms_ssim_params([w, h, ow, h], 1.0, 0);
            let [r, d] = &images[i];
            self.dispatch(&mut encoder, HORIZONTAL, &p, &[r, d, &rows4, &rows1], (ow.div_ceil(16), h.div_ceil(16)));
            let partials = scratch.storage("ms_ssim partials", i, u64::from(groups.0 * groups.1 * 16));
            let p = ms_ssim_params([ow, h, ow, oh], 1.0, groups.0);
            self.dispatch(&mut encoder, VERTICAL, &p, &[&rows4, &rows1, &partials], groups);
            encoder.copy_buffer_to_buffer(&partials, 0, &readback, at, u64::from(groups.0 * groups.1) * 16);
        }
        self.queue.submit([encoder.finish()]);
        let bytes = read_buffer(&self.device, &readback, readback.size())?;
        // Held until the results are read: no other call may use these buffers before.
        drop(scratch);
        // Each scale's partials are 16 bytes per workgroup, in order: l, c, s and padding.
        let partials = bytes.as_chunks::<16>().0;
        let mut scales = [[0.0f32; 3]; SCALES];
        let mut first = 0;
        for (scale, &(ow, oh, groups, _)) in scales.iter_mut().zip(&layout) {
            let n = groups.0 as usize * groups.1 as usize;
            let mut sums = [0.0f64; 3];
            for partial in &partials[first..first + n] {
                let words = partial.as_chunks::<4>().0;
                for (sum, word) in sums.iter_mut().zip(words) {
                    *sum += f64::from(f32::from_le_bytes(*word));
                }
            }
            first += n;
            let count = f64::from(ow) * f64::from(oh);
            *scale = sums.map(|s| narrow(s / count));
        }
        Ok(ms_ssim::combine(&scales))
    }

    fn dispatch(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        kernel: usize,
        params: &[u8; 32],
        buffers: &[&wgpu::Buffer],
        groups: (u32, u32),
    ) {
        let pipeline = &self.ms_ssim[kernel];
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ms_ssim params"),
            contents: params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }];
        for (binding, buffer) in (1..).zip(buffers) {
            entries.push(wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() });
        }
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ms_ssim"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Runs `pipeline` once per component and reads back each run's partials
    /// (`partial_bytes` each). `setup(i)` gives the params, the workgroup grid and the number of
    /// partials for component `i`.
    fn run(
        &self,
        pipeline: &wgpu::ComputePipeline,
        reference: &GpuComponents,
        distorted: &GpuComponents,
        partial_bytes: u64,
        setup: impl Fn(usize) -> ([u8; 32], (u32, u32), u32),
    ) -> Result<Vec<Vec<u8>>, Error> {
        let mut scratch = self.scratch.lock();
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("metric") });
        let mut readbacks = Vec::new();
        for i in 0..reference.buffers.len() {
            let (params, groups, count) = setup(i);
            let size = u64::from(count.max(1)) * partial_bytes;
            let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("metric params"),
                contents: &params,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let partials = scratch.storage("metric partials", i, size);
            let readback = scratch.readback("metric readback", i, size);
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("metric"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: reference.buffers[i].as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: distorted.buffers[i].as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: partials.as_entire_binding() },
                ],
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(groups.0, groups.1, 1);
            }
            encoder.copy_buffer_to_buffer(&partials, 0, &readback, 0, size);
            readbacks.push((readback, u64::from(count) * partial_bytes));
        }
        self.queue.submit([encoder.finish()]);
        let buffers: Vec<(&wgpu::Buffer, u64)> = readbacks.iter().map(|(b, used)| (b, *used)).collect();
        let bytes = read_buffers(&self.device, &buffers)?;
        // Held until the results are read: no other call may use these buffers before.
        drop(scratch);
        Ok(bytes)
    }
}

/// `v` as an f32, as the C code's `float` results.
#[expect(clippy::cast_possible_truncation, reason = "narrowing to f32 is the point")]
const fn narrow(v: f64) -> f32 {
    v as f32
}

/// x264's SSIM constants C1 and C2 for code values up to `max`, scaled for 8×8 windows.
fn ssim_constants(max: u32) -> (f32, f32) {
    let max = f64::from(max);
    (
        narrow((0.01 * 0.01 * max * max * 64.0 + 0.5).floor()),
        narrow((0.03 * 0.03 * max * max * 64.0 * 63.0 + 0.5).floor()),
    )
}

/// A 32-byte uniform block starting with four u32 values.
fn params(words: [u32; 4]) -> [u8; 32] {
    let mut p = [0u8; 32];
    for (i, w) in words.iter().enumerate() {
        p[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    p
}

/// The MS-SSIM kernels' uniform block: four u32 sizes, the divisor and the workgroup columns.
fn ms_ssim_params(sizes: [u32; 4], divisor: f32, groups_x: u32) -> [u8; 32] {
    let mut p = params(sizes);
    p[16..20].copy_from_slice(&divisor.to_le_bytes());
    p[20..24].copy_from_slice(&groups_x.to_le_bytes());
    p
}
