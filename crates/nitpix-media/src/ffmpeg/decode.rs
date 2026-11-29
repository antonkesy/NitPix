//! Video decoding with automatic hardware acceleration and software fallback (R-13).
//!
//! Hardware frames are downloaded to the CPU (the copy path, D-03), or with zero-copy on Linux
//! handed out as DMA-BUFs (M3a, D-67). If the hardware decoder
//! can't handle a stream, FFmpeg falls back to software inside `get_format`, and NitPix reports
//! which one is actually used once frames arrive.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::convert::cstr_or;
use crate::Error;

/// Whether to try hardware decoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HwDecode {
    /// Use the first hardware API that works for this stream, else software.
    #[default]
    Auto,
    /// Software only (forced fallback, R-13).
    Off,
}

/// A hardware decoding API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HwApi {
    /// VA-API (Linux).
    Vaapi,
    /// NVDEC through CUDA.
    Cuda,
    /// Direct3D 11 Video Acceleration (Windows).
    D3d11va,
    /// Direct3D 12 Video Acceleration (Windows).
    D3d12va,
}

impl HwApi {
    /// Tried in this order by [`HwDecode::Auto`].
    #[must_use]
    pub const fn candidates() -> &'static [Self] {
        if cfg!(windows) { &[Self::D3d12va, Self::D3d11va, Self::Cuda] } else { &[Self::Vaapi, Self::Cuda] }
    }

    /// Name for the UI and logs.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Vaapi => "VAAPI",
            Self::Cuda => "NVDEC (CUDA)",
            Self::D3d11va => "D3D11VA",
            Self::D3d12va => "D3D12VA",
        }
    }

    const fn device_type(self) -> ffi::AVHWDeviceType {
        match self {
            Self::Vaapi => ffi::AV_HWDEVICE_TYPE_VAAPI,
            Self::Cuda => ffi::AV_HWDEVICE_TYPE_CUDA,
            Self::D3d11va => ffi::AV_HWDEVICE_TYPE_D3D11VA,
            Self::D3d12va => ffi::AV_HWDEVICE_TYPE_D3D12VA,
        }
    }

    fn from_device_type(t: ffi::AVHWDeviceType) -> Option<Self> {
        Self::all().into_iter().find(|api| api.device_type() == t)
    }

    const fn all() -> [Self; 4] {
        [Self::Vaapi, Self::Cuda, Self::D3d11va, Self::D3d12va]
    }

    /// The pixel format of this API's hardware frames.
    const fn pixel_format(self) -> ffi::AVPixelFormat {
        match self {
            Self::Vaapi => ffi::AV_PIX_FMT_VAAPI,
            Self::Cuda => ffi::AV_PIX_FMT_CUDA,
            Self::D3d11va => ffi::AV_PIX_FMT_D3D11,
            Self::D3d12va => ffi::AV_PIX_FMT_D3D12,
        }
    }
}

impl fmt::Display for HwApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Bytes copied from hardware frames to the CPU since start (the M3a zero-copy check).
static DOWNLOADED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Bytes copied from hardware frames to the CPU so far.
pub fn downloaded_bytes() -> u64 {
    DOWNLOADED_BYTES.load(Ordering::Relaxed)
}

/// A decoded frame: in CPU memory, or exported from a VAAPI surface as DMA-BUFs (M3a).
#[derive(Debug)]
pub enum Received {
    /// A frame in CPU memory.
    Cpu(AVFrame),
    /// A VAAPI surface exported as DMA-BUFs.
    #[cfg(target_os = "linux")]
    DmaBuf {
        /// Timestamps, color tags and side data; its surface is kept alive by `dmabuf`.
        props: AVFrame,
        /// The planes.
        dmabuf: nitpix_core::hw::DmaBufFrame,
        /// NV12 or P010.
        format: nitpix_core::PixelFormat,
    },
}

/// A video decoder, in software or on a hardware device.
pub struct Decoder {
    ctx: AVCodecContext,
    codec_name: String,
    /// The hardware device attached, if any. Frames may still come out in software if
    /// `get_format` found the stream unsupported; see [`Decoder::last_frame_hw`].
    device: Option<HwApi>,
    last_frame_hw: Option<bool>,
    /// Export VAAPI frames as DMA-BUFs instead of downloading them (M3a).
    zero_copy: bool,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("codec_name", &self.codec_name)
            .field("device", &self.device)
            .field("zero_copy", &self.zero_copy)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// `codec_data`: export quantizers and motion vectors with each frame (R-49); only software
    /// decoders do, so the caller passes `HwDecode::Off` with it.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when there is no decoder for the codec or it can't be opened.
    pub fn open(codecpar: &AVCodecParameters, hw: HwDecode, codec_data: bool) -> Result<Self, Error> {
        let codec = AVCodec::find_decoder(codecpar.codec_id)
            .ok_or_else(|| Error::Decode(format!("no decoder for codec id {}", codecpar.codec_id)))?;
        let codec_name = codec.name().to_string_lossy().into_owned();

        let new_context = || -> Result<AVCodecContext, Error> {
            let mut ctx = AVCodecContext::new(&codec);
            ctx.apply_codecpar(codecpar).map_err(|e| Error::Decode(format!("codec parameters: {e}")))?;
            // SAFETY: the context is valid and not opened yet, so plain field writes are fine.
            let raw = unsafe { &mut *ctx.as_mut_ptr() };
            raw.thread_count = 0; // auto
            raw.get_format = Some(get_format);
            if codec_data {
                raw.export_side_data |=
                    super::c_flag(ffi::AV_CODEC_EXPORT_DATA_MVS | ffi::AV_CODEC_EXPORT_DATA_VIDEO_ENC_PARAMS);
            }
            Ok(ctx)
        };

        if hw == HwDecode::Auto {
            for &api in HwApi::candidates() {
                if !supports_device(&codec, api) {
                    continue;
                }
                let device = match AVHWDeviceContext::create(api.device_type(), None, None, 0) {
                    Ok(device) => device,
                    Err(e) => {
                        tracing::debug!(%api, codec = %codec_name, "hardware device unavailable: {e}");
                        continue;
                    }
                };
                let mut ctx = new_context()?;
                ctx.set_hw_device_ctx(device);
                match ctx.open(None) {
                    Ok(_) => {
                        tracing::info!(%api, codec = %codec_name, "hardware decoding enabled");
                        return Ok(Self { ctx, codec_name, device: Some(api), last_frame_hw: None, zero_copy: false });
                    }
                    Err(e) => tracing::debug!(%api, codec = %codec_name, "opening hardware decoder failed: {e}"),
                }
            }
            tracing::info!(codec = %codec_name, "no hardware decoder available, using software");
        }

        let mut ctx = new_context()?;
        ctx.open(None).map_err(|e| Error::Decode(format!("opening decoder {codec_name}: {e}")))?;
        Ok(Self { ctx, codec_name, device: None, last_frame_hw: None, zero_copy: false })
    }

    /// Hand out VAAPI frames as DMA-BUFs instead of downloading them. Only VAAPI on Linux
    /// supports it; elsewhere this has no effect.
    pub fn set_zero_copy(&mut self, on: bool) {
        self.zero_copy = on && cfg!(target_os = "linux") && self.device == Some(HwApi::Vaapi);
    }

    /// Whether VAAPI frames are exported as DMA-BUFs.
    #[must_use]
    pub const fn zero_copy(&self) -> bool {
        self.zero_copy
    }

    /// FFmpeg's decoder name, e.g. `hevc`.
    #[must_use]
    pub fn codec_name(&self) -> &str {
        &self.codec_name
    }

    /// The hardware API actually decoding: `None` for software, and also before the first frame
    /// when it isn't known yet whether the hardware accepted the stream.
    #[must_use]
    pub const fn active_hw(&self) -> Option<HwApi> {
        match self.last_frame_hw {
            Some(true) => self.device,
            _ => None,
        }
    }

    /// Whether a hardware device is attached.
    #[must_use]
    pub const fn has_device(&self) -> bool {
        self.device.is_some()
    }

    /// Feeds a packet (or `None` to drain). Returns `false` if the decoder is full and frames
    /// must be received first.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the decoder rejects the packet.
    pub fn send(&mut self, packet: Option<&AVPacket>) -> Result<bool, Error> {
        match self.ctx.send_packet(packet) {
            // Draining twice is harmless.
            Ok(()) | Err(RsmpegError::DecoderFlushedError) => Ok(true),
            Err(RsmpegError::DecoderFullError) => Ok(false),
            Err(e) => Err(Error::Decode(format!("{}: {e}", self.codec_name))),
        }
    }

    /// The next decoded frame, or `None` if more input is needed or the decoder is drained.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when decoding fails or a hardware frame can't be downloaded or exported.
    pub fn receive(&mut self) -> Result<Option<Received>, Error> {
        let frame = match self.ctx.receive_frame() {
            Ok(frame) => frame,
            Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => return Ok(None),
            Err(e) => return Err(Error::Decode(format!("{}: {e}", self.codec_name))),
        };
        let is_hw = !frame.hw_frames_ctx.is_null();
        if self.last_frame_hw != Some(is_hw) {
            match (is_hw, self.device) {
                (true, Some(api)) => tracing::info!(%api, codec = %self.codec_name, "decoding on the GPU"),
                (false, Some(api)) => {
                    tracing::info!(%api, codec = %self.codec_name, "hardware can't decode this stream, using software");
                }
                _ => {}
            }
            self.last_frame_hw = Some(is_hw);
        }
        if !is_hw {
            return Ok(Some(Received::Cpu(frame)));
        }
        #[cfg(target_os = "linux")]
        if self.zero_copy {
            let mut props = AVFrame::new();
            // SAFETY: both frames are valid; this copies timestamps, color tags and side data only.
            unsafe { ffi::av_frame_copy_props(props.as_mut_ptr(), frame.as_ptr()) };
            props.set_width(frame.width);
            props.set_height(frame.height);
            match super::hw::export_dmabuf(frame) {
                Ok((dmabuf, format)) => return Ok(Some(Received::DmaBuf { props, dmabuf, format })),
                Err(why) => {
                    tracing::warn!(codec = %self.codec_name, "zero-copy unavailable ({why}), downloading frames instead");
                    self.zero_copy = false;
                    return Err(Error::ZeroCopyUnavailable(why));
                }
            }
        }
        Ok(Some(Received::Cpu(download(&frame)?)))
    }

    /// Drops buffered frames, e.g. after a seek.
    pub fn flush(&mut self) {
        self.ctx.flush_buffers();
    }
}

/// Copies a hardware frame to the CPU, counting the bytes (the copy path).
pub(crate) fn download(frame: &AVFrame) -> Result<AVFrame, Error> {
    let mut cpu = AVFrame::new();
    cpu.hwframe_transfer_data(frame).map_err(|e| Error::Decode(format!("downloading hardware frame: {e}")))?;
    // SAFETY: both frames are valid; this copies timestamps, color tags and side data only.
    unsafe { ffi::av_frame_copy_props(cpu.as_mut_ptr(), frame.as_ptr()) };
    let bytes = cpu.image_get_buffer_size(1).unwrap_or(0) as u64;
    DOWNLOADED_BYTES.fetch_add(bytes, Ordering::Relaxed);
    Ok(cpu)
}

fn supports_device(codec: &AVCodec, api: HwApi) -> bool {
    if api == HwApi::Vaapi && !vaapi_libraries_present() {
        return false;
    }
    (0..).map_while(|i| codec.hw_config(i)).any(|c| {
        c.device_type == api.device_type()
            && c.methods & super::c_flag(ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) != 0
    })
}

/// The FFmpeg build loads libva lazily through generated stubs that abort the process if the
/// library is missing, so check that the system has it before creating a VAAPI device.
#[cfg(target_os = "linux")]
fn vaapi_libraries_present() -> bool {
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    }
    const RTLD_LAZY: c_int = 1;
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| {
        let missing: Vec<&CStr> = [c"libva.so.2", c"libva-drm.so.2"]
            .into_iter()
            // SAFETY: dlopen with a NUL-terminated name; the handle is never closed, which is
            // what FFmpeg's stubs do with the same libraries anyway.
            .filter(|name| unsafe { dlopen(name.as_ptr(), RTLD_LAZY) }.is_null())
            .collect();
        if !missing.is_empty() {
            tracing::info!("VAAPI unavailable: {missing:?} not found");
        }
        missing.is_empty()
    })
}

#[cfg(not(target_os = "linux"))]
const fn vaapi_libraries_present() -> bool {
    false
}

/// Picks the hardware pixel format of the attached device if FFmpeg offers it, else the first
/// software format (FFmpeg's own fallback when the hardware can't decode the stream).
unsafe extern "C" fn get_format(
    ctx: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    // SAFETY: FFmpeg calls this with a valid context.
    let wanted = unsafe { device_api(ctx) }.map(HwApi::pixel_format);
    let mut first_software = ffi::AV_PIX_FMT_NONE;
    let mut p = formats;
    loop {
        // SAFETY: `p` is in the list, which FFmpeg terminates with AV_PIX_FMT_NONE.
        let format = unsafe { *p };
        if format == ffi::AV_PIX_FMT_NONE {
            return first_software;
        }
        if Some(format) == wanted {
            return format;
        }
        // SAFETY: av_pix_fmt_desc_get takes any value and returns a static descriptor or NULL.
        let desc = unsafe { ffi::av_pix_fmt_desc_get(format) };
        // SAFETY: NULL or a static descriptor.
        let desc = unsafe { desc.as_ref() };
        if first_software == ffi::AV_PIX_FMT_NONE
            && desc.is_some_and(|d| d.flags & u64::from(ffi::AV_PIX_FMT_FLAG_HWACCEL) == 0)
        {
            first_software = format;
        }
        // SAFETY: `format` wasn't the terminator, so the list goes on.
        p = unsafe { p.add(1) };
    }
}

/// The API of the hardware device attached to `ctx`.
///
/// # Safety
/// `ctx` must be a valid codec context.
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates buffer data with av_malloc, aligned for any type")]
unsafe fn device_api(ctx: *const ffi::AVCodecContext) -> Option<HwApi> {
    // SAFETY: per the caller.
    let buffer = unsafe { (*ctx).hw_device_ctx };
    // SAFETY: hw_device_ctx is NULL or a valid AVBufferRef.
    let buffer = unsafe { buffer.as_ref() }?;
    // SAFETY: the buffer of a hw_device_ctx wraps an AVHWDeviceContext.
    let device = unsafe { &*buffer.data.cast::<ffi::AVHWDeviceContext>() };
    HwApi::from_device_type(device.type_)
}

/// FFmpeg's one-letter picture type: I, P, B, …
pub(crate) fn picture_type(t: ffi::AVPictureType) -> char {
    // SAFETY: av_get_picture_type_char accepts any value and returns a plain char.
    char::from(unsafe { ffi::av_get_picture_type_char(t) }.cast_unsigned())
}

/// The quantizers and motion vectors a decoder exported with a frame (R-49), if any.
#[expect(clippy::cast_ptr_alignment, reason = "FFmpeg allocates side data with av_malloc, aligned for any type")]
pub(crate) fn codec_data(frame: &ffi::AVFrame) -> Option<nitpix_core::CodecData> {
    use nitpix_core::{CodecData, MotionVector, QpBlock, QpMap, QpScale};
    let side_data = |kind| {
        // SAFETY: the frame is valid; the result is NULL or side data owned by the frame.
        let sd = unsafe { ffi::av_frame_get_side_data(frame, kind) };
        // SAFETY: NULL or valid side data, with `size` valid bytes at `data`.
        unsafe { sd.as_ref() }.map(|sd| (sd.data, sd.size))
    };
    let qp = side_data(ffi::AV_FRAME_DATA_VIDEO_ENC_PARAMS).and_then(|(data, size)| {
        if size < size_of::<ffi::AVVideoEncParams>() {
            return None;
        }
        // SAFETY: side data of this type is an AVVideoEncParams (FFmpeg aligns side data).
        let par = unsafe { &*(data as *const ffi::AVVideoEncParams) };
        let scale = match par.type_ {
            ffi::AV_VIDEO_ENC_PARAMS_H264 => QpScale::H264,
            ffi::AV_VIDEO_ENC_PARAMS_VP9 => QpScale::QIndex,
            ffi::AV_VIDEO_ENC_PARAMS_MPEG2 => QpScale::Mpeg2,
            _ => return None,
        };
        let blocks = (0..par.nb_blocks as usize)
            .filter_map(|i| {
                let offset = par.blocks_offset + i * par.block_size;
                if offset + size_of::<ffi::AVVideoBlockParams>() > size {
                    return None;
                }
                // SAFETY: in bounds (checked above); as av_video_enc_params_block computes it.
                let block = unsafe { data.add(offset) };
                // SAFETY: an AVVideoBlockParams lies there, maybe unaligned.
                let b = unsafe { std::ptr::read_unaligned(block.cast::<ffi::AVVideoBlockParams>()) };
                Some(QpBlock {
                    x: super::dim(b.src_x),
                    y: super::dim(b.src_y),
                    w: super::dim(b.w),
                    h: super::dim(b.h),
                    qp: par.qp + b.delta_qp,
                })
            })
            .collect();
        Some(QpMap { scale, frame_qp: par.qp, blocks })
    });
    let motion = side_data(ffi::AV_FRAME_DATA_MOTION_VECTORS).map(|(data, size)| {
        let n = size / size_of::<ffi::AVMotionVector>();
        (0..n)
            .map(|i| {
                // SAFETY: the side data is an array of `n` AVMotionVector, so entry `i` is in it.
                let entry = unsafe { data.add(i * size_of::<ffi::AVMotionVector>()) };
                // SAFETY: an AVMotionVector lies there, maybe unaligned.
                let mv = unsafe { std::ptr::read_unaligned(entry.cast::<ffi::AVMotionVector>()) };
                let scale = f32::from(mv.motion_scale.max(1));
                let dst = [f32::from(mv.dst_x), f32::from(mv.dst_y)];
                MotionVector {
                    direction: mv.source.signum() as i8,
                    w: mv.w,
                    h: mv.h,
                    // FFmpeg: src = dst + motion / motion_scale, with sub-pixel precision.
                    src: [dst[0] + mv.motion_x as f32 / scale, dst[1] + mv.motion_y as f32 / scale],
                    dst,
                }
            })
            .collect()
    });
    (qp.is_some() || motion.is_some()).then_some(CodecData { qp, motion })
}

/// Names of the side data attached to a frame (R-37).
pub(crate) fn side_data_names(frame: &ffi::AVFrame) -> Vec<String> {
    let n = usize::try_from(frame.nb_side_data).unwrap_or(0);
    if frame.side_data.is_null() || n == 0 {
        return Vec::new();
    }
    // SAFETY: side_data has nb_side_data valid entries.
    let entries = unsafe { std::slice::from_raw_parts(frame.side_data, n) };
    entries
        .iter()
        .map(|&sd| {
            // SAFETY: each entry points to valid side data.
            let kind = unsafe { (*sd).type_ };
            // SAFETY: av_frame_side_data_name returns a static string or NULL.
            cstr_or(unsafe { ffi::av_frame_side_data_name(kind) }, "unknown")
        })
        .collect()
}
