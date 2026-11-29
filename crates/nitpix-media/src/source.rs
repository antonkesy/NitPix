//! [`Source`]: exact, frame-number based access to a video file.
//!
//! - Frame `n` is always the `n`-th frame in presentation order (D-19), whatever the GOP layout.
//! - Asking for the next few frames decodes forward; anything else seeks to the keyframe before
//!   the target and decodes up to it. Every frame decoded on the way is cached (D-20), so
//!   stepping back within the GOP is instant.
//! - If hardware decoding produces a pixel format NitPix has no layout for, the source reopens
//!   the decoder in software and carries on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use nitpix_core::{Frame, Rational, Timestamp};
#[cfg(target_os = "linux")]
use nitpix_core::{FrameInfo, FrameStorage, HwHandle};
use rsmpeg::avcodec::{AVCodecParameters, AVPacket};
use rsmpeg::ffi;

use crate::Error;
use crate::ffmpeg::convert::{frame_color, pixel_format, to_frame};
use crate::ffmpeg::decode::{Decoder, HwDecode, Received, codec_data, picture_type, side_data_names};
use crate::ffmpeg::demux::{Demuxer, RawVideoOptions};
use crate::ffmpeg::probe::{frame_hdr, media_info};
use crate::index::FrameIndex;
use crate::info::{DecoderInfo, FrameMeta, MediaInfo};

/// Decode forward instead of seeking when the target is at most this many frames ahead.
const SEQUENTIAL_WINDOW: usize = 48;
/// How often a seek falls back to an earlier keyframe before giving up.
/// A zero-copy frame from the decoder (M3a); there are none outside Linux.
#[cfg(target_os = "linux")]
type HwPayload = (nitpix_core::hw::DmaBufFrame, nitpix_core::PixelFormat);
#[cfg(not(target_os = "linux"))]
type HwPayload = std::convert::Infallible;

const SEEK_ATTEMPTS: usize = 4;

/// How to open a source.
#[derive(Clone, Copy, Debug)]
pub struct OpenOptions {
    /// Hardware decoding.
    pub hw: HwDecode,
    /// Set for headerless raw video (R-03).
    pub raw: Option<RawVideoOptions>,
    /// Memory budget of the decoded-frame cache (D-20).
    pub cache_bytes: usize,
    /// Hand hardware frames out as DMA-BUFs instead of downloading them (M3a, Linux VAAPI
    /// only). The caller must be able to import them (`nitpix_gpu::interop`).
    pub zero_copy: bool,
    /// Export quantizers and motion vectors with each frame (R-49). Decodes in software.
    pub codec_data: bool,
    /// Frames per second of an image sequence (R-54); 24 if unset.
    pub sequence_rate: Option<Rational>,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            hw: HwDecode::Auto,
            raw: None,
            cache_bytes: 512 << 20,
            zero_copy: false,
            codec_data: false,
            sequence_rate: None,
        }
    }
}

/// A decoded frame with its metadata. Cloning shares the pixels.
#[derive(Clone, Debug)]
pub struct DecodedFrame {
    /// The pixels.
    pub frame: Frame,
    /// Timestamps, picture type and side data.
    pub meta: FrameMeta,
}

/// A video file opened for exact, random access to its frames (R-02, D-19).
pub struct Source {
    path: PathBuf,
    options: OpenOptions,
    info: MediaInfo,
    index: FrameIndex,
    demuxer: Demuxer,
    codecpar: AVCodecParameters,
    decoder: Decoder,
    /// Frame number the decoder outputs next when decoding sequentially, if known.
    next: Option<usize>,
    /// A packet the decoder refused because its output queue was full.
    pending: Option<AVPacket>,
    drained: bool,
    cache: FrameCache,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("path", &self.path)
            .field("frames", &self.index.len())
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl Source {
    /// Opens a file, builds its frame index and decodes the first frame. This reads the whole
    /// file once, so call it off the UI thread (rule 5).
    ///
    /// # Errors
    ///
    /// [`Error::Open`], [`Error::NoVideoStream`] or a decoding error when the file can't be
    /// opened, indexed or its first frame decoded.
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self, Error> {
        let started = Instant::now();
        let demuxer = Demuxer::open(path, options.raw.as_ref())?;
        let codecpar = demuxer.codecpar();
        let mut info = media_info(path, &demuxer);
        let time_base = demuxer.time_base();

        let mut scanner = Demuxer::open(path, options.raw.as_ref())?;
        let index = if let Some(index) = FrameIndex::from_packets(&scanner.scan_packets()?, time_base) {
            index
        } else {
            tracing::info!(path = %path.display(), "packets lack timestamps, indexing by decoding");
            index_by_decoding(&mut scanner, &codecpar, time_base)?
        };
        drop(scanner);
        if index.is_empty() {
            return Err(Error::Open { path: path.to_owned(), message: "no video frames".into() });
        }
        info.video.frame_count = index.len();

        // Only software decoders export quantizers and motion vectors (D-89).
        let hw = if options.codec_data { HwDecode::Off } else { options.hw };
        let mut decoder = Decoder::open(&codecpar, hw, options.codec_data)?;
        decoder.set_zero_copy(options.zero_copy);
        let cache = FrameCache::new(options.cache_bytes);
        let mut source = Self {
            path: path.to_owned(),
            options,
            info,
            index,
            demuxer,
            codecpar,
            decoder,
            next: Some(0),
            pending: None,
            drained: false,
            cache,
        };

        let first = source.frame(0)?;
        source.info.video.frame_color = first.meta.color;
        source.info.video.decoder =
            DecoderInfo { name: source.decoder.codec_name().to_owned(), hw: source.decoder.active_hw() };
        tracing::info!(
            path = %path.display(),
            frames = source.index.len(),
            decoder = %source.info.video.decoder.describe(),
            elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "opened source"
        );
        Ok(source)
    }

    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the source is.
    #[must_use]
    pub const fn info(&self) -> &MediaInfo {
        &self.info
    }

    /// The frame index.
    #[must_use]
    pub const fn index(&self) -> &FrameIndex {
        &self.index
    }

    /// Number of frames.
    #[must_use]
    pub const fn frame_count(&self) -> usize {
        self.index.len()
    }

    /// Frame `number` in presentation order, exactly.
    ///
    /// # Errors
    ///
    /// [`Error::FrameOutOfRange`], or the seek or decoding error.
    pub fn frame(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        if number >= self.index.len() {
            return Err(Error::FrameOutOfRange { number, count: self.index.len() });
        }
        if let Some(frame) = self.cache.get(number) {
            return Ok(frame);
        }
        match self.decode_to(number) {
            // The decoder already switched to downloading; the frame in flight was lost.
            Err(Error::ZeroCopyUnavailable(_)) => {
                self.next = None;
                self.decode_to(number)
            }
            Err(Error::UnsupportedPixelFormat(format)) if self.decoder.has_device() => {
                tracing::warn!(%format, "hardware decoder output has no NitPix layout, switching to software");
                self.decoder = Decoder::open(&self.codecpar, HwDecode::Off, self.options.codec_data)?;
                self.info.video.decoder.hw = None;
                self.next = None;
                self.decode_to(number)
            }
            result => result,
        }
    }

    /// Frame `number` with its pixels on the CPU, downloading a zero-copy frame if needed (for the
    /// inspector, which reads samples). Not cached.
    ///
    /// # Errors
    ///
    /// As [`Source::frame`].
    pub fn frame_cpu(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        if let Some(frame) = self.cache.get(number).filter(|f| f.frame.cpu_planes().is_some()) {
            return Ok(frame);
        }
        let zero_copy = self.decoder.zero_copy();
        self.decoder.set_zero_copy(false);
        self.next = None;
        let result = self.seek_and_decode(number);
        self.decoder.set_zero_copy(zero_copy);
        self.next = None;
        result
    }

    /// Stops handing out zero-copy frames, e.g. because importing them failed (M3a).
    pub fn disable_zero_copy(&mut self) {
        if self.decoder.zero_copy() {
            tracing::warn!(path = %self.path.display(), "zero-copy frames can't be displayed, downloading frames instead");
            self.decoder.set_zero_copy(false);
            self.next = None;
        }
    }

    fn decode_to(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        let sequential = self.next.is_some_and(|next| number >= next && number - next <= SEQUENTIAL_WINDOW);
        if sequential {
            while let Some(frame) = self.decode_next()? {
                self.cache.insert(frame.clone());
                match frame.meta.number.cmp(&number) {
                    std::cmp::Ordering::Equal => return Ok(frame),
                    std::cmp::Ordering::Greater => break,
                    std::cmp::Ordering::Less => {}
                }
            }
        }
        self.seek_and_decode(number)
    }

    fn seek_and_decode(&mut self, number: usize) -> Result<DecodedFrame, Error> {
        let mut key = self.index.keyframe_at_or_before(number).unwrap_or(0);
        for _ in 0..SEEK_ATTEMPTS {
            let pts = self.index.get(key).map(|f| f.pts).unwrap_or_default();
            self.demuxer.seek(pts)?;
            self.reset_decoder();
            while let Some(frame) = self.decode_next()? {
                let n = frame.meta.number;
                if n >= key {
                    self.cache.insert(frame.clone());
                }
                if n == number {
                    return Ok(frame);
                }
                if n > number {
                    break; // landed past the target: try an earlier keyframe
                }
            }
            if key == 0 {
                break;
            }
            key = self.index.keyframe_at_or_before(key - 1).unwrap_or(0);
        }
        Err(Error::Seek(format!("frame {number} was never decoded")))
    }

    fn reset_decoder(&mut self) {
        self.decoder.flush();
        self.pending = None;
        self.drained = false;
        self.next = None;
    }

    /// The next frame in presentation order from the current position, or `None` at the end.
    fn decode_next(&mut self) -> Result<Option<DecodedFrame>, Error> {
        loop {
            if let Some(received) = self.decoder.receive()? {
                let (av, dmabuf): (_, Option<HwPayload>) = match received {
                    Received::Cpu(av) => (av, None),
                    #[cfg(target_os = "linux")]
                    Received::DmaBuf { props, dmabuf, format } => (props, Some((dmabuf, format))),
                };
                let ts =
                    if av.best_effort_timestamp == ffi::AV_NOPTS_VALUE { av.pts } else { av.best_effort_timestamp };
                let Some(number) = self.index.number_of(ts) else {
                    tracing::warn!(pts = ts, "decoded frame is not in the index, skipped");
                    continue;
                };
                let indexed = self.index.get(number).copied();
                let pts = Timestamp::new(ts, self.index.time_base());
                let mut color = frame_color(&av);
                if let Some((_, Some(range))) = pixel_format(av.format) {
                    color.range = range;
                }
                let frame = match dmabuf {
                    None => to_frame(&av, pts)?,
                    #[cfg(target_os = "linux")]
                    Some((dmabuf, format)) => {
                        let (width, height) = (crate::ffmpeg::dim(av.width), crate::ffmpeg::dim(av.height));
                        let info = FrameInfo { width, height, format, color };
                        Frame::new(pts, info, FrameStorage::HwSurface(HwHandle::new(dmabuf)))?
                    }
                    #[cfg(not(target_os = "linux"))]
                    Some(never) => match never {},
                };
                if number == 0 {
                    self.fill_frame_hdr(&av);
                }
                let meta = FrameMeta {
                    number,
                    pts,
                    dts: (av.pkt_dts != ffi::AV_NOPTS_VALUE).then_some(av.pkt_dts),
                    picture_type: picture_type(av.pict_type),
                    key_frame: av.flags & crate::ffmpeg::c_flag(ffi::AV_FRAME_FLAG_KEY) != 0,
                    packet_size: indexed.and_then(|f| f.packet_size),
                    side_data: side_data_names(&av),
                    codec_data: codec_data(&av).map(std::sync::Arc::new),
                    color,
                };
                self.next = Some(number + 1);
                return Ok(Some(DecodedFrame { frame, meta }));
            }
            if self.drained {
                return Ok(None);
            }
            let packet = match self.pending.take() {
                Some(packet) => Some(packet),
                None => self.demuxer.read_video_packet()?,
            };
            if let Some(packet) = packet {
                if !self.decoder.send(Some(&packet))? {
                    self.pending = Some(packet);
                }
            } else {
                self.decoder.send(None)?;
                self.drained = true;
            }
        }
    }

    /// Streams often carry HDR metadata only in the bitstream; take it from the first frame.
    fn fill_frame_hdr(&mut self, av: &ffi::AVFrame) {
        let from_frame = frame_hdr(av);
        let hdr = &mut self.info.video.hdr;
        hdr.mastering_display = hdr.mastering_display.or(from_frame.mastering_display);
        hdr.content_light = hdr.content_light.or(from_frame.content_light);
        hdr.hdr10_plus |= from_frame.hdr10_plus;
        hdr.dolby_vision |= from_frame.dolby_vision;
    }

    /// The options the source was opened with.
    #[must_use]
    pub const fn options(&self) -> &OpenOptions {
        &self.options
    }
}

/// Decodes the whole stream once to learn each frame's timestamp, for streams whose packets have
/// none.
fn index_by_decoding(
    demuxer: &mut Demuxer,
    codecpar: &AVCodecParameters,
    time_base: Rational,
) -> Result<FrameIndex, Error> {
    let mut decoder = Decoder::open(codecpar, HwDecode::Off, false)?;
    let mut frames = Vec::new();
    let mut collect = |decoder: &mut Decoder| -> Result<(), Error> {
        while let Some(Received::Cpu(av)) = decoder.receive()? {
            frames.push((av.best_effort_timestamp, av.flags & crate::ffmpeg::c_flag(ffi::AV_FRAME_FLAG_KEY) != 0));
        }
        Ok(())
    };
    while let Some(packet) = demuxer.read_video_packet()? {
        while !decoder.send(Some(&packet))? {
            collect(&mut decoder)?;
        }
        collect(&mut decoder)?;
    }
    decoder.send(None)?;
    collect(&mut decoder)?;
    Ok(FrameIndex::from_decoded(frames, time_base))
}

/// Recently decoded frames, least recently used evicted first once over budget (D-20).
struct FrameCache {
    max_bytes: usize,
    used: usize,
    tick: u64,
    frames: HashMap<usize, (DecodedFrame, u64)>,
}

impl FrameCache {
    fn new(max_bytes: usize) -> Self {
        Self { max_bytes, used: 0, tick: 0, frames: HashMap::new() }
    }

    fn get(&mut self, number: usize) -> Option<DecodedFrame> {
        self.tick += 1;
        let tick = self.tick;
        self.frames.get_mut(&number).map(|(frame, used)| {
            *used = tick;
            frame.clone()
        })
    }

    fn insert(&mut self, frame: DecodedFrame) {
        // Zero-copy frames hold decoder surfaces; caching them would starve the decoder's pool.
        if frame.frame.cpu_planes().is_none() {
            return;
        }
        let size = frame_bytes(&frame.frame);
        if size > self.max_bytes {
            return;
        }
        self.tick += 1;
        if let Some((old, _)) = self.frames.insert(frame.meta.number, (frame, self.tick)) {
            self.used -= frame_bytes(&old.frame);
        }
        self.used += size;
        while self.used > self.max_bytes {
            let Some((&oldest, _)) = self.frames.iter().min_by_key(|(_, (_, t))| *t) else { break };
            if let Some((evicted, _)) = self.frames.remove(&oldest) {
                self.used -= frame_bytes(&evicted.frame);
            }
        }
    }
}

fn frame_bytes(frame: &Frame) -> usize {
    frame.cpu_planes().map_or(0, |planes| planes.iter().map(|p| p.data().len()).sum())
}
