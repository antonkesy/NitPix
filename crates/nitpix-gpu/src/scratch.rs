//! Reusable GPU buffers for the metric kernels. Allocating full-frame buffers per call costs more
//! than the kernels (fresh memory is zeroed by the kernel), so temporaries are kept by name and
//! size. A [`Scratch`] is locked for a whole metric call, which also keeps two callers from
//! sharing buffers.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug)]
pub(crate) struct Scratch {
    device: wgpu::Device,
    buffers: Mutex<HashMap<(&'static str, usize, u64), wgpu::Buffer>>,
}

pub(crate) struct ScratchGuard<'a> {
    device: &'a wgpu::Device,
    buffers: MutexGuard<'a, HashMap<(&'static str, usize, u64), wgpu::Buffer>>,
}

impl Scratch {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self { device: device.clone(), buffers: Mutex::new(HashMap::new()) }
    }

    pub(crate) fn lock(&self) -> ScratchGuard<'_> {
        ScratchGuard {
            device: &self.device,
            buffers: self.buffers.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
        }
    }
}

impl ScratchGuard<'_> {
    /// A storage buffer (also a copy source) of at least `size` bytes for `(name, index)`.
    pub(crate) fn storage(&mut self, name: &'static str, index: usize, size: u64) -> wgpu::Buffer {
        self.get(name, index, size, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC)
    }

    /// A buffer the CPU can map for reading.
    pub(crate) fn readback(&mut self, name: &'static str, index: usize, size: u64) -> wgpu::Buffer {
        self.get(name, index, size, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
    }

    fn get(&mut self, name: &'static str, index: usize, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let size = size.max(4).next_multiple_of(4);
        self.buffers
            .entry((name, index, size))
            .or_insert_with(|| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(name),
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            })
            .clone()
    }
}
