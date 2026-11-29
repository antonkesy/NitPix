//! Core types shared by every NitPix crate: [`Frame`], [`PixelFormat`], [`ColorInfo`], color
//! math and source timing.
//!
//! This crate knows nothing about the GPU or FFmpeg. GPU textures and hardware surfaces
//! travel through it as opaque handles that `nitpix-gpu` and `nitpix-media` downcast (D-05).

#![forbid(unsafe_code)]

pub mod codec_data;
pub mod color;
pub mod colorimetry;
/// This crate's error type.
pub mod error;
pub mod format;
pub mod frame;
#[cfg(unix)]
pub mod hw;
pub mod time;
pub mod timeline;

pub use codec_data::{CodecData, MotionVector, QpBlock, QpMap, QpScale};
pub use color::{ChromaLocation, ColorInfo, ColorRange, Matrix, Primaries, Transfer};
pub use error::{Error, Result};
pub use format::{PixelFormat, PlaneLayout};
pub use frame::{Frame, FrameInfo, FrameStorage, GpuHandle, HwHandle, Plane, PlaneSample, Sample, f16_to_f32};
pub use time::{Rational, Timestamp};
pub use timeline::SourceTiming;
