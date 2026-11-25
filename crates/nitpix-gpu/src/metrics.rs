//! Metric kernels (R-18): PSNR, SSIM and MS-SSIM on the GPU, checked against the CPU references in
//! `nitpix-metrics`.
//!
//! Components are uploaded once per frame ([`MetricKernels::upload`]) and shared by every
//! metric. Each kernel reduces to one partial result per workgroup; the CPU adds those up in 64
//! bits.

use std::sync::{Arc, Mutex, mpsc};

use nitpix_metrics::ms_ssim::{self, SCALES};
use nitpix_metrics::{
    Component, MetricError, Psnr, Ssim, check_pair, psnr::ComponentMse, ssim::ComponentSsim, weights,
};
use wgpu::util::DeviceExt;

use crate::maps::{MapPacker, MetricMap};
use crate::scratch::Scratch;

/// A frame's components on the GPU.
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
                compilation_options: Default::default(),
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
                compilation_options: Default::default(),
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
        GpuComponents { info, buffers, pool: self.pool.clone() }
    }

    /// PSNR statistics, exactly as [`Psnr::compute`] gives them.
    pub fn psnr(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<Psnr, MetricError> {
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
        });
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
    pub fn ssim(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<Ssim, MetricError> {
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
            let max = f64::from(c.max);
            let c1 = (0.01 * 0.01 * max * max * 64.0 + 0.5).floor() as f32;
            let c2 = (0.03 * 0.03 * max * max * 64.0 * 63.0 + 0.5).floor() as f32;
            let mut p = params([c.width, wx, wy, groups.0]);
            p[16..20].copy_from_slice(&c1.to_le_bytes());
            p[20..24].copy_from_slice(&c2.to_le_bytes());
            (p, groups, groups.0 * groups.1)
        });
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
        let max = f64::from(c.max);
        let c1 = (0.01 * 0.01 * max * max * 64.0 + 0.5).floor() as f32;
        let c2 = (0.03 * 0.03 * max * max * 64.0 * 63.0 + 0.5).floor() as f32;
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
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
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
    pub fn ms_ssim(&self, reference: &GpuComponents, distorted: &GpuComponents) -> Result<f64, MetricError> {
        ms_ssim::check(&reference.info, &distorted.info)?;
        let luma = &reference.info[0];
        let divisor = ms_ssim::scale_divisor(luma.max);
        let mut sizes = vec![(luma.width, luma.height)];
        for _ in 1..SCALES {
            let (w, h) = *sizes.last().expect("not empty");
            sizes.push((w / 2 + (w & 1), h / 2 + (h & 1)));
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
            for (from, to) in images[i - 1].iter().zip(&images[i]) {
                let p = ms_ssim_params([w, h, sw, sh], 1.0, 0);
                let groups = (sw.div_ceil(16), sh.div_ceil(16));
                self.dispatch(&mut encoder, DECIMATE, &p, &[from, to], groups);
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
        let bytes = self.read(&readback);
        let mut scales = [[0.0f32; 3]; SCALES];
        for (i, &(ow, oh, groups, at)) in layout.iter().enumerate() {
            let n = u64::from(groups.0 * groups.1) as usize;
            let mut sums = [0.0f64; 3];
            for k in 0..n {
                let base = at as usize + 16 * k;
                for (c, sum) in sums.iter_mut().enumerate() {
                    let word = bytes[base + 4 * c..base + 4 * c + 4].try_into().expect("4 bytes");
                    *sum += f64::from(f32::from_le_bytes(word));
                }
            }
            let count = f64::from(ow) * f64::from(oh);
            scales[i] = sums.map(|s| (s / count) as f32);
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
        for (i, buffer) in buffers.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: buffer.as_entire_binding() });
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

    /// Maps a readback buffer after the last submit and copies it out.
    fn read(&self, buffer: &wgpu::Buffer) -> Vec<u8> {
        let (tx, rx) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map callback ran").expect("mapping metric results");
        let bytes = buffer.slice(..).get_mapped_range().expect("mapped above").to_vec();
        buffer.unmap();
        bytes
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
    ) -> Vec<Vec<u8>> {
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
        let (tx, rx) = mpsc::channel();
        for (i, (buffer, _)) in readbacks.iter().enumerate() {
            let tx = tx.clone();
            buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send((i, r));
            });
        }
        drop(tx);
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        for (i, result) in rx.iter() {
            result.unwrap_or_else(|e| panic!("mapping metric results {i}: {e}"));
        }
        readbacks
            .into_iter()
            .map(|(buffer, used)| {
                let bytes = buffer.slice(..used).get_mapped_range().expect("mapped above").to_vec();
                buffer.unmap();
                bytes
            })
            .collect()
    }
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
