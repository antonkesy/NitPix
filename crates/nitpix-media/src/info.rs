//! What NitPix knows about a source (R-36) and about each decoded frame (R-37).

use std::path::PathBuf;

use nitpix_core::{ColorInfo, PixelFormat, Rational, Timestamp};

use crate::HwApi;

#[derive(Clone, Debug, PartialEq)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub file_size: Option<u64>,
    /// Demuxer name, e.g. `mov,mp4,m4a,3gp,3g2,mj2`.
    pub container: String,
    pub container_long: String,
    pub duration_secs: Option<f64>,
    /// Overall bit rate of the file.
    pub bit_rate: Option<i64>,
    pub video: VideoInfo,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub stream_index: usize,
    pub codec: String,
    pub codec_long: String,
    pub profile: Option<String>,
    pub level: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub sample_aspect_ratio: Option<Rational>,
    pub display_aspect_ratio: Option<Rational>,
    /// FFmpeg's name, e.g. `yuv420p10le`.
    pub pixel_format_name: String,
    /// `None` if NitPix has no layout for it.
    pub pixel_format: Option<PixelFormat>,
    pub bit_depth: Option<u8>,
    /// e.g. `4:2:0`.
    pub chroma_subsampling: Option<String>,
    /// Stream-level color tags, as ffprobe `-show_streams` reports them.
    pub color: ColorInfo,
    /// FFmpeg's names for the stream-level tags.
    pub color_names: ColorNames,
    /// Color tags of the first decoded frame. Streams often leave tags unset that the bitstream
    /// carries per frame (D-45).
    pub frame_color: ColorInfo,
    pub hdr: HdrInfo,
    pub avg_frame_rate: Option<Rational>,
    pub r_frame_rate: Option<Rational>,
    pub time_base: Rational,
    /// Exact, from the frame index (D-19).
    pub frame_count: usize,
    pub duration_secs: Option<f64>,
    pub bit_rate: Option<i64>,
    pub decoder: DecoderInfo,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorNames {
    pub primaries: String,
    pub transfer: String,
    pub matrix: String,
    pub range: String,
    pub chroma_location: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HdrInfo {
    pub mastering_display: Option<MasteringDisplay>,
    pub content_light: Option<ContentLight>,
    pub hdr10_plus: bool,
    pub dolby_vision: bool,
}

/// SMPTE ST 2086 mastering display color volume. Values as stored (rationals).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// Red, green, blue primaries as (x, y) chromaticity.
    pub primaries: [(Rational, Rational); 3],
    pub white_point: (Rational, Rational),
    pub min_luminance: Rational,
    pub max_luminance: Rational,
}

/// CTA-861.3 content light level, in cd/m².
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentLight {
    pub max_cll: u32,
    pub max_fall: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecoderInfo {
    /// FFmpeg decoder name, e.g. `hevc`.
    pub name: String,
    /// `None` for software decoding.
    pub hw: Option<HwApi>,
}

impl DecoderInfo {
    pub fn describe(&self) -> String {
        match self.hw {
            Some(api) => format!("{} (hardware, {api})", self.name),
            None => format!("{} (software)", self.name),
        }
    }
}

/// Per-frame information (R-37).
#[derive(Clone, Debug, PartialEq)]
pub struct FrameMeta {
    /// Frame number in presentation order, from 0.
    pub number: usize,
    pub pts: Timestamp,
    pub dts: Option<i64>,
    /// `I`, `P`, `B`, … (`?` if unknown).
    pub picture_type: char,
    pub key_frame: bool,
    /// Size of the packet the frame was decoded from, from the frame index.
    pub packet_size: Option<u32>,
    /// Names of the frame's side data, e.g. `Mastering display metadata`.
    pub side_data: Vec<String>,
    /// Quantizers and motion vectors, when the source was opened to export them (R-49).
    pub codec_data: Option<std::sync::Arc<nitpix_core::CodecData>>,
    pub color: ColorInfo,
}
