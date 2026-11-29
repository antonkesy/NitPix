//! wgpu device setup, texture upload, WGSL kernels and hardware frame interop.
//!
//! Shaders live in `shaders/`, each with a CPU reference implementation used in tests (rule 9).
//! Only the `interop` module (from M3a) may use `unsafe` (D-15).

#![deny(unsafe_code)]

mod context;
pub mod delta_e;
pub mod display;
pub mod flip;
pub mod inspect;
#[cfg_attr(target_os = "linux", expect(unsafe_code, reason = "DMA-BUF import through wgpu-hal (D-15)"))]
pub mod interop;
pub mod maps;
pub mod metrics;
mod readback;
pub mod scopes;
mod scratch;
pub mod view;

pub use context::{AdapterPreference, AdapterSummary, Error, GpuContext, list_adapters, primary_backends};
pub use readback::{clear_and_read_back, read_r32f, read_rgba8, read_rgba16f, read_texture};
pub use wgpu;
