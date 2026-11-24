//! Core types shared by every NitPix crate: [`Frame`], [`PixelFormat`], [`ColorInfo`],
//! the [`Node`] trait and the per-slot [`Pipeline`].
//!
//! This crate knows nothing about the GPU or FFmpeg. GPU textures and hardware surfaces
//! travel through it as opaque handles that `nitpix-gpu` and `nitpix-media` downcast (D-05).

#![forbid(unsafe_code)]

pub mod color;
pub mod colorimetry;
pub mod error;
pub mod format;
pub mod frame;
pub mod graph;
#[cfg(unix)]
pub mod hw;
pub mod node;
pub mod time;
pub mod timeline;

pub use color::{ChromaLocation, ColorInfo, ColorRange, Matrix, Primaries, Transfer};
pub use error::{Error, Result};
pub use format::PixelFormat;
pub use frame::{Frame, FrameInfo, FrameStorage, GpuHandle, HwHandle, Plane, PlaneSample, Sample, f16_to_f32};
pub use graph::{CacheKey, Pipeline, SourceId};
pub use node::{FormatRequirement, Node, NodeCtx, NodeKind, ParamKind, ParamSpec, ParamValue};
pub use time::{Rational, Timestamp};
pub use timeline::SourceTiming;
