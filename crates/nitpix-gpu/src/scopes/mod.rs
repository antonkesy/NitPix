//! Scopes and statistics of a frame (R-42, R-45): histogram, waveform and vectorscope of the
//! normalized code values in `crate::display`'s `codes` texture, plus per-channel mean, min, max
//! and standard deviation, and an error histogram of two frames. Results come back
//! asynchronously ([`Pending`]), so the UI never waits for the GPU.

pub mod reference;

use std::sync::{Arc, Mutex};

use wgpu::util::DeviceExt;

/// Bins per axis.
pub const BINS: usize = 256;

/// Which part of the frame the scopes cover: `[x0, x1) × [y0, y1)` in source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Region {
    pub fn full(width: u32, height: u32) -> Self {
        Self { x0: 0, y0: 0, x1: width, y1: height }
    }

    pub fn pixels(&self) -> u64 {
        u64::from(self.x1.saturating_sub(self.x0)) * u64::from(self.y1.saturating_sub(self.y0))
    }
}

/// Statistics of one channel in normalized code values (multiply by the format's maximum for
/// code values).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelStats {
    pub mean: f64,
    pub min: f64,
    pub max: f64,
    pub std_dev: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scopes {
    /// Per channel (Y, U, V or R, G, B), 256 bins of the normalized value.
    pub histogram: [Vec<u32>; 3],
    /// Per channel, `level * 256 + column`: how many pixels of each column (the region's width
    /// spread over 256) have each level.
    pub waveform: [Vec<u32>; 3],
    /// `cr * 256 + cb`.
    pub vectorscope: Vec<u32>,
    pub stats: [ChannelStats; 3],
    pub pixels: u64,
}

/// A computation in flight; [`Pending::take`] returns the result once the GPU is done.
pub struct Pending<T> {
    result: Arc<Mutex<Option<T>>>,
}

impl<T> Pending<T> {
    /// The result, if it has arrived. Call `device.poll(PollType::Poll)` now and then (egui's
    /// renderer does) so the mapping callback runs.
    pub fn take(&self) -> Option<T> {
        self.result.lock().ok()?.take()
    }

    /// Waits for the result (tests, headless use).
    pub fn wait(self, device: &wgpu::Device) -> T {
        loop {
            if let Some(r) = self.take() {
                return r;
            }
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
    }
}

pub struct ScopeKernels {
    device: wgpu::Device,
    queue: wgpu::Queue,
    accumulate: wgpu::ComputePipeline,
    stats: wgpu::ComputePipeline,
    error: wgpu::ComputePipeline,
}

impl ScopeKernels {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let pipeline = |label, kernel: &str, entry| {
            let source = format!("{}\n{kernel}", include_str!("../../shaders/scopes.wgsl"));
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
            accumulate: pipeline("scopes", include_str!("../../shaders/scopes_accumulate.wgsl"), "accumulate"),
            stats: pipeline("scope stats", include_str!("../../shaders/scopes_stats.wgsl"), "stats"),
            error: pipeline("error histogram", include_str!("../../shaders/scopes_error.wgsl"), "error_histogram"),
        }
    }

    /// Scopes and statistics of `codes` (a `crate::display::DisplayTexture`'s code values)
    /// within `region`. `yuv`: the channels are Y, Cb, Cr (else R, G, B).
    pub fn compute(&self, codes: &wgpu::TextureView, region: Region, yuv: bool) -> Pending<Scopes> {
        let (w, h) = (region.x1 - region.x0, region.y1 - region.y0);
        let groups16 = (w.div_ceil(16).max(1), h.div_ceil(16).max(1));
        let groups8 = (w.div_ceil(8).max(1), h.div_ceil(8).max(1));
        let hist = self.zeroed(3 * BINS * 4);
        let wave = self.zeroed(3 * BINS * BINS * 4);
        let vector = self.zeroed(BINS * BINS * 4);
        let partial_bytes = u64::from(groups8.0 * groups8.1) * 64;
        let partials = self.storage(partial_bytes);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let tex = wgpu::BindingResource::TextureView(codes);
        self.dispatch(
            &mut encoder,
            &self.accumulate,
            region,
            yuv,
            0,
            1.0,
            &[tex.clone(), hist.as_entire_binding(), wave.as_entire_binding(), vector.as_entire_binding()],
            groups16,
        );
        self.dispatch(
            &mut encoder,
            &self.stats,
            region,
            yuv,
            groups8.0,
            1.0,
            &[tex, partials.as_entire_binding()],
            groups8,
        );
        let sizes = [hist.size(), wave.size(), vector.size(), partial_bytes];
        let readback = self.readback(sizes.iter().sum());
        let mut at = 0;
        for (buffer, size) in [&hist, &wave, &vector, &partials].into_iter().zip(sizes) {
            encoder.copy_buffer_to_buffer(buffer, 0, &readback, at, size);
            at += size;
        }
        self.queue.submit([encoder.finish()]);
        let pixels = region.pixels();
        self.map(readback, move |bytes| {
            let words = |from: usize, n: usize| -> Vec<u32> {
                bytes[from..from + 4 * n].as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
            };
            let histogram: Vec<u32> = words(0, 3 * BINS);
            let waveform: Vec<u32> = words(3 * BINS * 4, 3 * BINS * BINS);
            let vectorscope = words((3 * BINS + 3 * BINS * BINS) * 4, BINS * BINS);
            let floats: Vec<f32> = bytes[(3 * BINS + 4 * BINS * BINS) * 4..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|w| f32::from_le_bytes(*w))
                .collect();
            let stats = reference::combine_partials(floats.as_chunks::<16>().0, pixels);
            Scopes {
                histogram: std::array::from_fn(|c| histogram[c * BINS..(c + 1) * BINS].to_vec()),
                waveform: std::array::from_fn(|c| waveform[c * BINS * BINS..(c + 1) * BINS * BINS].to_vec()),
                vectorscope,
                stats,
                pixels,
            }
        })
    }

    /// Histogram of the largest channel difference |A − B| in code value steps (`max_code`: the
    /// format's largest code value), 256 bins, the last one holding 255 and more.
    pub fn error_histogram(
        &self,
        codes_a: &wgpu::TextureView,
        codes_b: &wgpu::TextureView,
        region: Region,
        max_code: f32,
    ) -> Pending<Vec<u32>> {
        let (w, h) = (region.x1 - region.x0, region.y1 - region.y0);
        let errors = self.zeroed(BINS * 4);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let bindings = [
            wgpu::BindingResource::TextureView(codes_a),
            wgpu::BindingResource::TextureView(codes_b),
            errors.as_entire_binding(),
        ];
        let scale = max_code / BINS as f32;
        self.dispatch(
            &mut encoder,
            &self.error,
            region,
            false,
            0,
            scale,
            &bindings,
            (w.div_ceil(16).max(1), h.div_ceil(16).max(1)),
        );
        let readback = self.readback(errors.size());
        encoder.copy_buffer_to_buffer(&errors, 0, &readback, 0, errors.size());
        self.queue.submit([encoder.finish()]);
        self.map(readback, |bytes| bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect())
    }

    fn zeroed(&self, bytes: usize) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scope bins"),
            contents: &vec![0u8; bytes],
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        })
    }

    fn storage(&self, bytes: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope partials"),
            size: bytes.max(4),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }

    fn readback(&self, bytes: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope readback"),
            size: bytes.max(4),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Maps `buffer` and turns its bytes into the result once the GPU is done.
    fn map<T: Send + 'static>(
        &self,
        buffer: wgpu::Buffer,
        make: impl FnOnce(&[u8]) -> T + Send + 'static,
    ) -> Pending<T> {
        let result = Arc::new(Mutex::new(None));
        let (slot, mapped) = (result.clone(), buffer.clone());
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            if r.is_ok() {
                let value = make(&mapped.slice(..).get_mapped_range().expect("mapped"));
                mapped.unmap();
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(value);
                }
            }
        });
        Pending { result }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        region: Region,
        yuv: bool,
        groups_x: u32,
        error_scale: f32,
        bindings: &[wgpu::BindingResource],
        groups: (u32, u32),
    ) {
        let words = [region.x0, region.y0, region.x1, region.y1, u32::from(yuv), groups_x, error_scale.to_bits(), 0];
        let params: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scope params"),
            contents: &params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }];
        for (i, resource) in bindings.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: resource.clone() });
        }
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scopes"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }
}
