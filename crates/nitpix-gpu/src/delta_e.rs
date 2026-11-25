//! Mean color difference of two frames on the GPU (R-51, D-92): CIEDE2000 for SDR, ΔE ITP for
//! HDR, from the display path's working textures. CPU reference:
//! [`nitpix_metrics::delta_e::mean_delta_e`].

use std::sync::mpsc;

use nitpix_core::Primaries;
use nitpix_core::colorimetry::{HDR_WHITE_NITS, Mat3, rgb_to_xyz};
use nitpix_metrics::delta_e::{DeltaEKind, working_to_709};
use wgpu::util::DeviceExt;

use crate::scratch::Scratch;

pub struct DeltaEKernels {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    scratch: Scratch,
}

const GROUP: u32 = 16;

impl DeltaEKernels {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("delta e"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/delta_e.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("delta e"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { device: device.clone(), queue: queue.clone(), pipeline, scratch: Scratch::new(device) }
    }

    /// The mean ΔE of two `width` × `height` working textures (`crate::display`). Waits for the
    /// GPU: call it off the UI thread.
    pub fn mean(
        &self,
        reference: &wgpu::TextureView,
        test: &wgpu::TextureView,
        width: u32,
        height: u32,
        kind: DeltaEKind,
    ) -> f64 {
        let groups = (width.div_ceil(GROUP), height.div_ceil(GROUP));
        let count = u64::from(groups.0 * groups.1);
        let mut scratch = self.scratch.lock();
        let partials = scratch.storage("delta e partials", 0, count * 4);
        let readback = scratch.readback("delta e readback", 0, count * 4);
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("delta e params"),
            contents: &params(width, height, kind, groups.0),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("delta e"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(reference) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(test) },
                wgpu::BindGroupEntry { binding: 3, resource: partials.as_entire_binding() },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        encoder.copy_buffer_to_buffer(&partials, 0, &readback, 0, count * 4);
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        readback.slice(..count * 4).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map callback ran").expect("mapping ΔE results");
        let sum: f64 = readback
            .slice(..count * 4)
            .get_mapped_range()
            .expect("mapped above")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| f64::from(f32::from_le_bytes(*w)))
            .sum();
        readback.unmap();
        sum / (f64::from(width) * f64::from(height))
    }
}

/// The `Params` block of `delta_e.wgsl`.
fn params(width: u32, height: u32, kind: DeltaEKind, groups_x: u32) -> Vec<u8> {
    let mode = match kind {
        DeltaEKind::Ciede2000 => 0u32,
        DeltaEKind::Itp => 1,
    };
    let mut bytes: Vec<u8> = [width, height, mode, groups_x].iter().flat_map(|v| v.to_le_bytes()).collect();
    let rows = |m: Mat3| m.0.map(|r| [r[0], r[1], r[2], 0.0]);
    let xyz = rgb_to_xyz(Primaries::Bt709);
    // D65 white: the XYZ of BT.709 white.
    let white = xyz.apply([1.0; 3]);
    for row in rows(working_to_709()).iter().chain(&rows(xyz)).chain(&[[white[0], white[1], white[2], HDR_WHITE_NITS]])
    {
        bytes.extend(row.iter().flat_map(|v| v.to_le_bytes()));
    }
    bytes
}
