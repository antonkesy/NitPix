//! What NitPix knows about a source (R-36) and about each decoded frame (R-37).

use std::path::PathBuf;

use nitpix_core::{ColorInfo, PixelFormat, Rational, Timestamp};

use crate::HwApi;

/// A source as the info panel shows it (R-36).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaInfo {
    /// The file (or the sequence's directory or pattern).
    pub path: PathBuf,
    /// Size in bytes (the sum for a sequence).
    pub file_size: Option<u64>,
    /// Demuxer name, e.g. `mov,mp4,m4a,3gp,3g2,mj2`.
    pub container: String,
    /// The demuxer's long name.
    pub container_long: String,
    /// Duration of the file.
    pub duration_secs: Option<f64>,
    /// Overall bit rate of the file.
    pub bit_rate: Option<i64>,
    /// The video stream.
    pub video: VideoInfo,
}

/// The video stream's properties.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    /// Index of the stream in the container.
    pub stream_index: usize,
    /// FFmpeg's codec name, e.g. `hevc`.
    pub codec: String,
    /// The codec's long name.
    pub codec_long: String,
    /// Codec profile, e.g. `Main 10`.
    pub profile: Option<String>,
    /// Codec level as stored (e.g. 150 for HEVC level 5).
    pub level: Option<i32>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Sample (pixel) aspect ratio.
    pub sample_aspect_ratio: Option<Rational>,
    /// Display aspect ratio.
    pub display_aspect_ratio: Option<Rational>,
    /// FFmpeg's name, e.g. `yuv420p10le`.
    pub pixel_format_name: String,
    /// `None` if NitPix has no layout for it.
    pub pixel_format: Option<PixelFormat>,
    /// Bits per sample.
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
    /// HDR metadata of the stream.
    pub hdr: HdrInfo,
    /// Average frame rate.
    pub avg_frame_rate: Option<Rational>,
    /// FFmpeg's `r_frame_rate`: the lowest rate that represents every timestamp.
    pub r_frame_rate: Option<Rational>,
    /// The stream's time base.
    pub time_base: Rational,
    /// Exact, from the frame index (D-19).
    pub frame_count: usize,
    /// Duration of the stream.
    pub duration_secs: Option<f64>,
    /// Bit rate of the stream.
    pub bit_rate: Option<i64>,
    /// The decoder in use.
    pub decoder: DecoderInfo,
}

/// FFmpeg's names of the color tags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorNames {
    /// Primaries.
    pub primaries: String,
    /// Transfer.
    pub transfer: String,
    /// Matrix.
    pub matrix: String,
    /// Range.
    pub range: String,
    /// Chroma location.
    pub chroma_location: String,
}

/// HDR metadata of a stream or frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrInfo {
    /// Mastering display color volume, if present.
    pub mastering_display: Option<MasteringDisplay>,
    /// Content light level, if present.
    pub content_light: Option<ContentLight>,
    /// Whether HDR10+ dynamic metadata is present.
    pub hdr10_plus: bool,
    /// Whether Dolby Vision metadata is present.
    pub dolby_vision: bool,
}

/// SMPTE ST 2086 mastering display color volume. Values as stored (rationals).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// Red, green, blue primaries as (x, y) chromaticity.
    pub primaries: [(Rational, Rational); 3],
    /// White point as (x, y) chromaticity.
    pub white_point: (Rational, Rational),
    /// Minimum luminance in cd/m².
    pub min_luminance: Rational,
    /// Maximum luminance in cd/m².
    pub max_luminance: Rational,
}

/// CTA-861.3 content light level, in cd/m².
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentLight {
    /// Maximum content light level.
    pub max_cll: u32,
    /// Maximum frame-average light level.
    pub max_fall: u32,
}

/// Which decoder is in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecoderInfo {
    /// FFmpeg decoder name, e.g. `hevc`.
    pub name: String,
    /// `None` for software decoding.
    pub hw: Option<HwApi>,
}

impl DecoderInfo {
    /// e.g. "hevc (hardware, VAAPI)".
    #[must_use]
    pub fn describe(&self) -> String {
        self.hw.map_or_else(|| format!("{} (software)", self.name), |api| format!("{} (hardware, {api})", self.name))
    }
}

/// Per-frame information (R-37).
#[derive(Clone, Debug, PartialEq)]
pub struct FrameMeta {
    /// Frame number in presentation order, from 0.
    pub number: usize,
    /// Presentation timestamp.
    pub pts: Timestamp,
    /// Decode timestamp, when known.
    pub dts: Option<i64>,
    /// `I`, `P`, `B`, … (`?` if unknown).
    pub picture_type: char,
    /// Whether the frame is a keyframe.
    pub key_frame: bool,
    /// Size of the packet the frame was decoded from, from the frame index.
    pub packet_size: Option<u32>,
    /// Names of the frame's side data, e.g. `Mastering display metadata`.
    pub side_data: Vec<String>,
    /// Quantizers and motion vectors, when the source was opened to export them (R-49).
    pub codec_data: Option<std::sync::Arc<nitpix_core::CodecData>>,
    /// The frame's color tags.
    pub color: ColorInfo,
}
