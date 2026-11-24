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
    pub width: u32,
    pub height: u32,
    pub pixel_format: PixelFormat,
    pub frame_rate: Rational,
}

/// One video packet as stored in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketInfo {
    pub pts: Option<i64>,
    pub dts: Option<i64>,
    pub key: bool,
    pub size: u32,
    /// The demuxer marks packets that decode but must not be shown (e.g. edit-list pre-roll).
    pub discard: bool,
}

pub struct Demuxer {
    ctx: AVFormatContextInput,
    stream: usize,
}

impl Demuxer {
    pub fn open(path: &Path, raw: Option<&RawVideoOptions>) -> Result<Self, Error> {
        let open_err = |message: String| Error::Open { path: path.to_owned(), message };
        let url = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| open_err(e.to_string()))?;
        let ctx = match raw {
            None => AVFormatContextInput::open(&url),
            Some(raw) => {
                let format = AVInputFormat::find(c"rawvideo").ok_or_else(|| open_err("no rawvideo demuxer".into()))?;
                let size = CString::new(format!("{}x{}", raw.width, raw.height)).expect("no NUL");
                let pix = CString::new(pixel_format_name(av_pixel_format(raw.pixel_format))).expect("no NUL");
                let rate = CString::new(format!("{}/{}", raw.frame_rate.num, raw.frame_rate.den)).expect("no NUL");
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

    pub fn stream_index(&self) -> usize {
        self.stream
    }

    pub fn time_base(&self) -> Rational {
        let tb = self.ctx.streams()[self.stream].time_base;
        Rational::new(i64::from(tb.num), i64::from(tb.den)).unwrap_or(Rational { num: 1, den: 1 })
    }

    pub fn codecpar(&self) -> AVCodecParameters {
        let mut copy = AVCodecParameters::new();
        copy.copy(&self.ctx.streams()[self.stream].codecpar());
        copy
    }

    pub(crate) fn context(&self) -> &AVFormatContextInput {
        &self.ctx
    }

    /// The next packet of the video stream, or `None` at the end of the file.
    pub fn read_video_packet(&mut self) -> Result<Option<AVPacket>, Error> {
        loop {
            match self.ctx.read_packet().map_err(|e| Error::Decode(format!("reading packet: {e}")))? {
                None => return Ok(None),
                Some(p) if p.stream_index as usize == self.stream => return Ok(Some(p)),
                Some(_) => continue,
            }
        }
    }

    /// Seeks so the next packets start at a keyframe at or before `pts` (stream time base).
    pub fn seek(&mut self, pts: i64) -> Result<(), Error> {
        self.ctx
            .seek(self.stream as i32, pts, ffi::AVSEEK_FLAG_BACKWARD as i32)
            .map_err(|e| Error::Seek(format!("to pts {pts}: {e}")))
    }

    /// Reads every video packet from the current position to the end (D-19).
    pub fn scan_packets(&mut self) -> Result<Vec<PacketInfo>, Error> {
        let mut packets = Vec::new();
        while let Some(p) = self.read_video_packet()? {
            packets.push(PacketInfo {
                pts: (p.pts != ffi::AV_NOPTS_VALUE).then_some(p.pts),
                dts: (p.dts != ffi::AV_NOPTS_VALUE).then_some(p.dts),
                key: p.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0,
                size: p.size as u32,
                discard: p.flags & ffi::AV_PKT_FLAG_DISCARD as i32 != 0,
            });
        }
        Ok(packets)
    }
}

fn is_attached_picture(disposition: i32) -> bool {
    disposition & ffi::AV_DISPOSITION_ATTACHED_PIC as i32 != 0
}
