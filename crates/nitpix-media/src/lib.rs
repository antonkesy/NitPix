//! Demux, decode, encode (FFmpeg), frame index and image loading.
//!
//! Raw FFmpeg calls live in the `ffmpeg` module, the only place in this crate allowed to use
//! `unsafe` (D-15).

#![deny(unsafe_code)]

mod error;
#[expect(unsafe_code, reason = "raw FFmpeg calls (D-15)")]
pub mod ffmpeg;
mod index;
mod info;
mod sequence;
mod source;
mod still;
pub mod worker;

pub use error::Error;
pub use ffmpeg::decode::{HwApi, HwDecode, downloaded_bytes};
pub use ffmpeg::demux::RawVideoOptions;
pub use ffmpeg::vmaf::{Vmaf, VmafModel, VmafOptions, VmafScores};
pub use ffmpeg::xpsnr::{Xpsnr, XpsnrFrame};
pub use index::{FrameIndex, IndexedFrame};
pub use info::{ColorNames, ContentLight, DecoderInfo, FrameMeta, HdrInfo, MasteringDisplay, MediaInfo, VideoInfo};
pub use sequence::{Sequence, is_sequence};
pub use source::{DecodedFrame, OpenOptions, Source};
pub use still::{Still, is_still_image};
pub use worker::{AnySource, Command, Event, FrameHook, SourceWorker};
