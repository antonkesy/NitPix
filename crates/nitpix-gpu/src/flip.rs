//! FLIP on the GPU (R-18): LDR-FLIP and HDR-FLIP, checked against the CPU reference in
//! `nitpix_metrics::flip`. Filters and exposures come from the CPU reference; the kernels do the
//! per-pixel work, and the mean is reduced per workgroup and summed in f64.

use std::sync::{Arc, Mutex, mpsc};

use nitpix_metrics::flip::{self, Exposures, RgbImage};
use wgpu::util::DeviceExt;

use crate::maps::{MapPacker, MetricMap};
use crate::scratch::{Scratch, ScratchGuard};

/// Image buffers no longer in use, kept for the next frame (allocating them costs more than
/// the kernels).
type Pool = Arc<Mutex<Vec<wgpu::Buffer>>>;

/// Spare image buffers kept per [`FlipKernels`].
const POOL_SIZE: usize = 6;

/// A linear BT.709 RGB image on the GPU.
pub struct GpuRgb {
    buffer: wgpu::Buffer,
    pub width: u32,
    pub height: u32,
    pool: Pool,
}

impl Drop for GpuRgb {
    fn drop(&mut self) {
        if let Ok(mut pool) = self.pool.lock()
            && pool.len() < POOL_SIZE
        {
            pool.push(self.buffer.clone());
        }
    }
}

pub struct FlipKernels {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: [wgpu::ComputePipeline; 7],
    scratch: Scratch,
    pool: Pool,
    packer: MapPacker,
}

const FROM_WORKING: usize = 0;
const PREPARE: usize = 1;
const SPATIAL_H: usize = 2;
const SPATIAL_V: usize = 3;
const FEATURE_H: usize = 4;
const FEATURE_V: usize = 5;
const MEAN: usize = 6;

impl FlipKernels {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let pipeline = |label, kernel: &str, entry| {
            let source = format!("{}\n{kernel}", include_str!("../shaders/flip.wgsl"));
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
            scratch: Scratch::new(device),
            packer: MapPacker::new(device),
            pool: Pool::default(),
            pipelines: [
                pipeline("flip from_working", include_str!("../shaders/flip_from_working.wgsl"), "from_working"),
                pipeline("flip prepare", include_str!("../shaders/flip_prepare.wgsl"), "prepare"),
                pipeline("flip spatial_h", include_str!("../shaders/flip_spatial_h.wgsl"), "spatial_h"),
                pipeline("flip spatial_v", include_str!("../shaders/flip_spatial_v.wgsl"), "spatial_v"),
                pipeline("flip feature_h", include_str!("../shaders/flip_feature_h.wgsl"), "feature_h"),
                pipeline("flip feature_v", include_str!("../shaders/flip_feature_v.wgsl"), "feature_v"),
                pipeline("flip mean", include_str!("../shaders/flip_mean.wgsl"), "mean"),
            ],
        }
    }

    pub fn upload(&self, image: &RgbImage) -> GpuRgb {
        let bytes: Vec<u8> = image.px.iter().flat_map(|p| [p[0], p[1], p[2], 0.0]).flat_map(f32::to_le_bytes).collect();
        let buffer = self.image_buffer(bytes.len() as u64);
        self.queue.write_buffer(&buffer, 0, &bytes);
        GpuRgb { buffer, width: image.width as u32, height: image.height as u32, pool: self.pool.clone() }
    }

    /// An image buffer of `size` bytes, from the pool if one is free.
    fn image_buffer(&self, size: u64) -> wgpu::Buffer {
        if let Ok(mut pool) = self.pool.lock()
            && let Some(i) = pool.iter().position(|b| b.size() == size)
        {
            return pool.swap_remove(i);
        }
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("flip rgb"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// A frame's linear BT.2020 working texture (`crate::display`) as linear BT.709 RGB, with
    /// colors outside BT.709 clamped (D-78).
    pub fn from_working(&self, working: &wgpu::TextureView, width: u32, height: u32) -> GpuRgb {
        let buffer = self.image_buffer(u64::from(width * height) * 16);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let m = crate::view::working_to_display().0;
        let mut p = params(width, height, 0, 0, 0.0, 0.0, 0);
        // mat3x3 columns, each padded to 16 bytes, at offset 32: row r, column c.
        for (r, row) in m.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                let at = 32 + c * 16 + r * 4;
                p[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        self.dispatch(
            &mut encoder,
            FROM_WORKING,
            &p,
            &[Binding::Texture(working), Binding::Buffer(&buffer)],
            grid(width, height),
        );
        self.queue.submit([encoder.finish()]);
        GpuRgb { buffer, width, height, pool: self.pool.clone() }
    }

    /// Reads an image back (for HDR exposures, which need the reference's median luminance).
    pub fn download(&self, image: &GpuRgb) -> RgbImage {
        let bytes = self.read(&mut self.scratch.lock(), &image.buffer, image.buffer.size());
        let px = bytes
            .as_chunks::<16>()
            .0
            .iter()
            .map(|p| std::array::from_fn(|c| f32::from_le_bytes(p[4 * c..4 * c + 4].try_into().expect("4 bytes"))))
            .collect();
        RgbImage { width: image.width as usize, height: image.height as usize, px }
    }

    /// Mean LDR-FLIP of two images of the same size.
    pub fn ldr(&self, reference: &GpuRgb, test: &GpuRgb, ppd: f32) -> f64 {
        self.run(reference, test, ppd, None)
    }

    /// Mean HDR-FLIP over `exposures` (from [`Exposures::of`] on the reference).
    pub fn hdr(&self, reference: &GpuRgb, test: &GpuRgb, ppd: f32, exposures: Exposures) -> f64 {
        self.run(reference, test, ppd, Some(exposures))
    }

    /// The FLIP error map of two images (R-44): one texel per pixel, LDR-FLIP or (with
    /// `exposures`) HDR-FLIP. The work is submitted; nothing waits for it.
    pub fn map(&self, reference: &GpuRgb, test: &GpuRgb, ppd: f32, exposures: Option<Exposures>) -> MetricMap {
        self.encode(reference, test, ppd, exposures, true).1.expect("asked for a map")
    }

    fn run(&self, reference: &GpuRgb, test: &GpuRgb, ppd: f32, exposures: Option<Exposures>) -> f64 {
        self.encode(reference, test, ppd, exposures, false).0.expect("asked for the mean")
    }

    /// FLIP's passes, then either the mean (read back) or the error map (packed into a texture).
    fn encode(
        &self,
        reference: &GpuRgb,
        test: &GpuRgb,
        ppd: f32,
        exposures: Option<Exposures>,
        map: bool,
    ) -> (Option<f64>, Option<MetricMap>) {
        let (w, h) = (reference.width, reference.height);
        let n = u64::from(w * h);
        let (ycx, cz) = flip::spatial_filters(ppd);
        let spatial: Vec<f32> = ycx.iter().zip(&cz).flat_map(|(a, b)| [a[0], a[1], b[0], b[1]]).collect();
        let feature: Vec<f32> = flip::feature_filter(ppd).iter().flat_map(|f| [f[0], f[1], f[2], 0.0]).collect();
        let filter_buffer = |values: &[f32]| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("flip filter"),
                contents: &values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(),
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let (spatial_buf, feature_buf) = (filter_buffer(&spatial), filter_buffer(&feature));
        let (spatial_taps, feature_taps) = (ycx.len() as u32, (feature.len() / 4) as u32);
        let mut scratch = self.scratch.lock();
        let (r_ycc, t_ycc) = (scratch.storage("flip ref", 0, n * 16), scratch.storage("flip test", 0, n * 16));
        let (r_tmp, t_tmp) = (scratch.storage("flip ref tmp", 0, n * 16), scratch.storage("flip test tmp", 0, n * 16));
        let color = scratch.storage("flip color", 0, n * 4);
        let error = scratch.storage("flip error", 0, n * 4);
        let cmax = flip::max_distance();
        let pccmax = flip::GPC * cmax;

        let mut encoder = self.device.create_command_encoder(&Default::default());
        let passes: Vec<(u32, f32)> = match exposures {
            None => vec![(0, 1.0)],
            Some(e) => (0..e.count).map(|i| (1, 2f32.powf(e.exposure(i)))).collect(),
        };
        for (k, (mode, m)) in passes.iter().enumerate() {
            let p = params(w, h, 0, *mode, *m, 0.0, 0);
            let linear = ((w * h).div_ceil(256), 1);
            self.dispatch(
                &mut encoder,
                PREPARE,
                &p,
                &[Binding::Buffer(&reference.buffer), Binding::Buffer(&r_ycc)],
                linear,
            );
            self.dispatch(&mut encoder, PREPARE, &p, &[Binding::Buffer(&test.buffer), Binding::Buffer(&t_ycc)], linear);
            let p = params(w, h, spatial_taps, 0, cmax, pccmax, 0);
            let b = [&r_ycc, &t_ycc, &spatial_buf, &r_tmp, &t_tmp].map(Binding::Buffer);
            self.dispatch(&mut encoder, SPATIAL_H, &p, &b, grid(w, h));
            let b = [&r_tmp, &t_tmp, &spatial_buf, &color].map(Binding::Buffer);
            self.dispatch(&mut encoder, SPATIAL_V, &p, &b, grid(w, h));
            let p = params(w, h, feature_taps, 0, 0.0, 0.0, 0);
            let b = [&r_ycc, &t_ycc, &feature_buf, &r_tmp, &t_tmp].map(Binding::Buffer);
            self.dispatch(&mut encoder, FEATURE_H, &p, &b, grid(w, h));
            let p = params(w, h, feature_taps, u32::from(k == 0), 0.0, 0.0, 0);
            let b = [&r_tmp, &t_tmp, &feature_buf, &color, &error].map(Binding::Buffer);
            self.dispatch(&mut encoder, FEATURE_V, &p, &b, grid(w, h));
        }
        if map {
            let m = self.packer.pack(&mut encoder, &error, (w, h), 1.0, 0.5);
            self.queue.submit([encoder.finish()]);
            return (None, Some(m));
        }
        let groups = (w * h).div_ceil(256);
        let groups_x = groups.min(65535);
        let groups_y = groups.div_ceil(groups_x);
        let partials = scratch.storage("flip partials", 0, u64::from(groups_x * groups_y) * 4);
        let p = params(w, h, 0, 0, 0.0, 0.0, groups_x);
        self.dispatch(
            &mut encoder,
            MEAN,
            &p,
            &[Binding::Buffer(&error), Binding::Buffer(&partials)],
            (groups_x, groups_y),
        );
        self.queue.submit([encoder.finish()]);
        let bytes = self.read(&mut scratch, &partials, u64::from(groups) * 4);
        let sum: f64 = bytes.as_chunks::<4>().0.iter().map(|b| f64::from(f32::from_le_bytes(*b))).sum();
        (Some(sum / n as f64), None)
    }

    fn dispatch(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        kernel: usize,
        params: &[u8; 80],
        bindings: &[Binding],
        groups: (u32, u32),
    ) {
        let pipeline = &self.pipelines[kernel];
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("flip params"),
            contents: params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }];
        for (i, b) in bindings.iter().enumerate() {
            let resource = match b {
                Binding::Buffer(buffer) => buffer.as_entire_binding(),
                Binding::Texture(view) => wgpu::BindingResource::TextureView(view),
            };
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource });
        }
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flip"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Copies `size` bytes of `buffer` back after the work submitted so far.
    fn read(&self, scratch: &mut ScratchGuard, buffer: &wgpu::Buffer, size: u64) -> Vec<u8> {
        let readback = scratch.readback("flip readback", 0, size);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, size);
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        readback.slice(..size).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map callback ran").expect("mapping FLIP results");
        let bytes = readback.slice(..size).get_mapped_range().expect("mapped above").to_vec();
        readback.unmap();
        bytes
    }
}

enum Binding<'a> {
    Buffer(&'a wgpu::Buffer),
    Texture(&'a wgpu::TextureView),
}

/// 16×16 workgroups covering a `w` × `h` image.
fn grid(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(16), h.div_ceil(16))
}

/// The `Params` block of `flip.wgsl` (the matrix stays zero unless set by the caller).
fn params(w: u32, h: u32, taps: u32, mode: u32, a: f32, b: f32, groups_x: u32) -> [u8; 80] {
    let mut p = [0u8; 80];
    let words = [w, h, taps, mode, a.to_bits(), b.to_bits(), groups_x, 0];
    for (i, v) in words.iter().enumerate() {
        p[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    p
}
