//! Instance, adapter and device setup.

use std::fmt;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("no suitable GPU adapter: {0}")]
    NoAdapter(#[from] wgpu::RequestAdapterError),

    #[error("could not create a GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),

    #[error("GPU poll failed: {0}")]
    Poll(#[from] wgpu::PollError),

    #[error("buffer readback failed: {0}")]
    Readback(String),
}

/// Which adapter to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterPreference {
    /// The software adapter: lavapipe on Vulkan, WARP on DX12. Used by CI and golden tests.
    Software,
    HighPerformance,
}

/// The backends NitPix uses: Vulkan on Linux, DX12 on Windows.
pub fn primary_backends() -> wgpu::Backends {
    if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN }
}

fn new_instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: primary_backends(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

/// A short description of an adapter, for logs and the `win-test` adapter check (D-31).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: wgpu::Backend,
    pub device_type: wgpu::DeviceType,
    pub driver: String,
    pub driver_info: String,
}

impl AdapterSummary {
    fn from_info(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend,
            device_type: info.device_type,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }

    pub fn is_software(&self) -> bool {
        self.device_type == wgpu::DeviceType::Cpu
    }
}

impl fmt::Display for AdapterSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({:?}, {:?}", self.name, self.backend, self.device_type)?;
        if !self.driver.is_empty() {
            write!(f, ", {} {}", self.driver, self.driver_info)?;
        }
        write!(f, ")")
    }
}

/// Every adapter on the primary backend.
pub fn list_adapters() -> Vec<AdapterSummary> {
    let instance = new_instance();
    block_on(instance.enumerate_adapters(primary_backends()))
        .iter()
        .map(|a| AdapterSummary::from_info(&a.get_info()))
        .collect()
}

/// A device without a window, for tests, golden images and compute work.
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    pub fn new_headless(preference: AdapterPreference) -> Result<Self, Error> {
        let instance = new_instance();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: preference == AdapterPreference::Software,
            compatible_surface: None,
            ..Default::default()
        }))?;
        // Zero-copy import (M3a) when the adapter has it.
        let required_features = crate::interop::zero_copy_features(&adapter);
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("nitpix headless"),
            required_features,
            ..Default::default()
        }))?;
        let ctx = Self { instance, adapter, device, queue };
        tracing::info!(adapter = %ctx.adapter_summary(), "created headless GPU device");
        Ok(ctx)
    }

    pub fn adapter_summary(&self) -> AdapterSummary {
        AdapterSummary::from_info(&self.adapter.get_info())
    }
}

/// Drives a wgpu future to completion. On native backends they are ready immediately or after a
/// device poll, so no async runtime is needed.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        std::thread::yield_now();
    }
}
