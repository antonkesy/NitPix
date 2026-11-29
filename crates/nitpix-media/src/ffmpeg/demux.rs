//! Opening a file and reading its video packets.

use std::ffi::CString;
use std::path::Path;

use nitpix_core::{PixelFormat, Rational};
use rsmpeg::avcodec::{AVCodecParameters, AVPacket};
use rsmpeg::avformat::{AVFormatContextInput, AVInputFormat};
use rsmpeg::avutil::AVDictionary;
use rsmpeg::ffi;

use super::convert::{av_pixel_format, pixel_format_name};
use crate::Error;

/// Parameters for headerless raw video (R-03). Y4M carries them in its header and needs none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawVideoOptions {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Sample layout of the file.
    pub pixel_format: PixelFormat,
    /// Frames per second.
    pub frame_rate: Rational,
}

/// One video packet as stored in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketInfo {
    /// Presentation timestamp, if the packet has one.
    pub pts: Option<i64>,
    /// Decode timestamp, if the packet has one.
    pub dts: Option<i64>,
    /// Whether the packet starts a keyframe.
    pub key: bool,
    /// Size in bytes.
    pub size: u32,
    /// The demuxer marks packets that decode but must not be shown (e.g. edit-list pre-roll).
    pub discard: bool,
}

/// A container opened for its first video stream.
pub struct Demuxer {
    ctx: AVFormatContextInput,
    stream: usize,
}

impl std::fmt::Debug for Demuxer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Demuxer").field("stream", &self.stream).finish_non_exhaustive()
    }
}

impl Demuxer {
    /// Opens `path`; `raw` describes headerless raw video (D-45).
    ///
    /// # Errors
    ///
    /// [`Error::Open`] when FFmpeg can't open the file, [`Error::NoVideoStream`] without video.
    pub fn open(path: &Path, raw: Option<&RawVideoOptions>) -> Result<Self, Error> {
        let open_err = |message: String| Error::Open { path: path.to_owned(), message };
        let url = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| open_err(e.to_string()))?;
        let ctx = match raw {
            None => AVFormatContextInput::open(&url),
            Some(raw) => {
                let format = AVInputFormat::find(c"rawvideo").ok_or_else(|| open_err("no rawvideo demuxer".into()))?;
                let c_string = |s: String| CString::new(s).map_err(|e| open_err(e.to_string()));
                let size = c_string(format!("{}x{}", raw.width, raw.height))?;
                let pix = c_string(pixel_format_name(av_pixel_format(raw.pixel_format)))?;
                let rate = c_string(format!("{}/{}", raw.frame_rate.num, raw.frame_rate.den))?;
                let mut options = Some(AVDictionary::new(c"video_size", &size, 0).set(c"pixel_format", &pix, 0).set(
                    c"framerate",
                    &rate,
                    0,
                ));
                AVFormatContextInput::builder().url(&url).format(&format).options(&mut options).open()
            }
        }
        .map_err(|e| open_err(e.to_string()))?;

        let stream = ctx
            .streams()
            .iter()
            .position(|s| s.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO && !is_attached_picture(s.disposition))
            .ok_or(Error::NoVideoStream)?;
        Ok(Self { ctx, stream })
    }

    /// Index of the video stream in the container.
    #[must_use]
    pub const fn stream_index(&self) -> usize {
        self.stream
    }

    /// The video stream's time base.
    #[must_use]
    pub fn time_base(&self) -> Rational {
        let tb = self.ctx.streams()[self.stream].time_base;
        Rational::new(i64::from(tb.num), i64::from(tb.den)).unwrap_or(Rational { num: 1, den: 1 })
    }

    /// A copy of the video stream's codec parameters.
    #[must_use]
    pub fn codecpar(&self) -> AVCodecParameters {
        let mut copy = AVCodecParameters::new();
        copy.copy(&self.ctx.streams()[self.stream].codecpar());
        copy
    }

    pub(crate) const fn context(&self) -> &AVFormatContextInput {
        &self.ctx
    }

    /// The next packet of the video stream, or `None` at the end of the file.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when reading fails.
    pub fn read_video_packet(&mut self) -> Result<Option<AVPacket>, Error> {
        loop {
            match self.ctx.read_packet().map_err(|e| Error::Decode(format!("reading packet: {e}")))? {
                None => return Ok(None),
                Some(p) if usize::try_from(p.stream_index).is_ok_and(|i| i == self.stream) => return Ok(Some(p)),
                Some(_) => {}
            }
        }
    }

    /// Seeks so the next packets start at a keyframe at or before `pts` (stream time base).
    ///
    /// # Errors
    ///
    /// [`Error::Seek`] when FFmpeg can't seek.
    pub fn seek(&mut self, pts: i64) -> Result<(), Error> {
        let stream = std::ffi::c_int::try_from(self.stream).map_err(|e| Error::Seek(e.to_string()))?;
        self.ctx
            .seek(stream, pts, super::c_flag(ffi::AVSEEK_FLAG_BACKWARD))
            .map_err(|e| Error::Seek(format!("to pts {pts}: {e}")))
    }

    /// Reads every video packet from the current position to the end (D-19).
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when reading fails.
    pub fn scan_packets(&mut self) -> Result<Vec<PacketInfo>, Error> {
        let mut packets = Vec::new();
        while let Some(p) = self.read_video_packet()? {
            packets.push(PacketInfo {
                pts: (p.pts != ffi::AV_NOPTS_VALUE).then_some(p.pts),
                dts: (p.dts != ffi::AV_NOPTS_VALUE).then_some(p.dts),
                key: p.flags & super::c_flag(ffi::AV_PKT_FLAG_KEY) != 0,
                size: super::dim(p.size),
                discard: p.flags & super::c_flag(ffi::AV_PKT_FLAG_DISCARD) != 0,
            });
        }
        Ok(packets)
    }
}

fn is_attached_picture(disposition: i32) -> bool {
    disposition & super::c_flag(ffi::AV_DISPOSITION_ATTACHED_PIC) != 0
}
