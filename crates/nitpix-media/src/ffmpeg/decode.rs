//! Video decoding with automatic hardware acceleration and software fallback (R-13).
//!
//! Hardware frames are downloaded to the CPU (the copy path, D-03/M3a). If the hardware decoder
//! can't handle a stream, FFmpeg falls back to software inside `get_format`, and NitPix reports
//! which one is actually used once frames arrive.

use std::fmt;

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
    Vaapi,
    Cuda,
    D3d11va,
    D3d12va,
}

impl HwApi {
    /// Tried in this order by [`HwDecode::Auto`].
    pub fn candidates() -> &'static [HwApi] {
        if cfg!(windows) { &[HwApi::D3d12va, HwApi::D3d11va, HwApi::Cuda] } else { &[HwApi::Vaapi, HwApi::Cuda] }
    }

    pub fn name(self) -> &'static str {
        match self {
            HwApi::Vaapi => "VAAPI",
            HwApi::Cuda => "NVDEC (CUDA)",
            HwApi::D3d11va => "D3D11VA",
            HwApi::D3d12va => "D3D12VA",
        }
    }

    fn device_type(self) -> ffi::AVHWDeviceType {
        match self {
            HwApi::Vaapi => ffi::AV_HWDEVICE_TYPE_VAAPI,
            HwApi::Cuda => ffi::AV_HWDEVICE_TYPE_CUDA,
            HwApi::D3d11va => ffi::AV_HWDEVICE_TYPE_D3D11VA,
            HwApi::D3d12va => ffi::AV_HWDEVICE_TYPE_D3D12VA,
        }
    }

    fn from_device_type(t: ffi::AVHWDeviceType) -> Option<Self> {
        Self::all().into_iter().find(|api| api.device_type() == t)
    }

    fn all() -> [HwApi; 4] {
        [HwApi::Vaapi, HwApi::Cuda, HwApi::D3d11va, HwApi::D3d12va]
    }

    /// The pixel format of this API's hardware frames.
    fn pixel_format(self) -> ffi::AVPixelFormat {
        match self {
            HwApi::Vaapi => ffi::AV_PIX_FMT_VAAPI,
            HwApi::Cuda => ffi::AV_PIX_FMT_CUDA,
            HwApi::D3d11va => ffi::AV_PIX_FMT_D3D11,
            HwApi::D3d12va => ffi::AV_PIX_FMT_D3D12,
        }
    }
}

impl fmt::Display for HwApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub struct Decoder {
    ctx: AVCodecContext,
    codec_name: String,
    /// The hardware device attached, if any. Frames may still come out in software if
    /// `get_format` found the stream unsupported; see [`Decoder::last_frame_hw`].
    device: Option<HwApi>,
    last_frame_hw: Option<bool>,
}

impl Decoder {
    pub fn open(codecpar: &AVCodecParameters, hw: HwDecode) -> Result<Self, Error> {
        let codec = AVCodec::find_decoder(codecpar.codec_id)
            .ok_or_else(|| Error::Decode(format!("no decoder for codec id {}", codecpar.codec_id)))?;
        let codec_name = codec.name().to_string_lossy().into_owned();

        let new_context = || -> Result<AVCodecContext, Error> {
            let mut ctx = AVCodecContext::new(&codec);
            ctx.apply_codecpar(codecpar).map_err(|e| Error::Decode(format!("codec parameters: {e}")))?;
            // SAFETY: plain field writes on a context that isn't opened yet.
            unsafe {
                let raw = ctx.as_mut_ptr();
                (*raw).thread_count = 0; // auto
                (*raw).get_format = Some(get_format);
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
                        return Ok(Self { ctx, codec_name, device: Some(api), last_frame_hw: None });
                    }
                    Err(e) => tracing::debug!(%api, codec = %codec_name, "opening hardware decoder failed: {e}"),
                }
            }
            tracing::info!(codec = %codec_name, "no hardware decoder available, using software");
        }

        let mut ctx = new_context()?;
        ctx.open(None).map_err(|e| Error::Decode(format!("opening decoder {codec_name}: {e}")))?;
        Ok(Self { ctx, codec_name, device: None, last_frame_hw: None })
    }

    pub fn codec_name(&self) -> &str {
        &self.codec_name
    }

    /// The hardware API actually decoding: `None` for software, and also before the first frame
    /// when it isn't known yet whether the hardware accepted the stream.
    pub fn active_hw(&self) -> Option<HwApi> {
        match self.last_frame_hw {
            Some(true) => self.device,
            _ => None,
        }
    }

    pub fn has_device(&self) -> bool {
        self.device.is_some()
    }

    /// Feeds a packet (or `None` to drain). Returns `false` if the decoder is full and frames
    /// must be received first.
    pub fn send(&mut self, packet: Option<&AVPacket>) -> Result<bool, Error> {
        match self.ctx.send_packet(packet) {
            Ok(()) => Ok(true),
            Err(RsmpegError::DecoderFullError) => Ok(false),
            // Draining twice is harmless.
            Err(RsmpegError::DecoderFlushedError) => Ok(true),
            Err(e) => Err(Error::Decode(format!("{}: {e}", self.codec_name))),
        }
    }

    /// The next decoded frame on the CPU, or `None` if more input is needed or the decoder is
    /// drained.
    pub fn receive(&mut self) -> Result<Option<AVFrame>, Error> {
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
                    tracing::info!(%api, codec = %self.codec_name, "hardware can't decode this stream, using software")
                }
                _ => {}
            }
            self.last_frame_hw = Some(is_hw);
        }
        if !is_hw {
            return Ok(Some(frame));
        }
        let mut cpu = AVFrame::new();
        cpu.hwframe_transfer_data(&frame).map_err(|e| Error::Decode(format!("downloading hardware frame: {e}")))?;
        // SAFETY: both frames are valid; this copies timestamps, color tags and side data only.
        unsafe { ffi::av_frame_copy_props(cpu.as_mut_ptr(), frame.as_ptr()) };
        Ok(Some(cpu))
    }

    /// Drops buffered frames, e.g. after a seek.
    pub fn flush(&mut self) {
        self.ctx.flush_buffers();
    }
}

fn supports_device(codec: &AVCodec, api: HwApi) -> bool {
    (0..).map_while(|i| codec.hw_config(i)).any(|c| {
        c.device_type == api.device_type() && c.methods & ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
    })
}

/// Picks the hardware pixel format of the attached device if FFmpeg offers it, else the first
/// software format (FFmpeg's own fallback when the hardware can't decode the stream).
unsafe extern "C" fn get_format(
    ctx: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    // SAFETY: FFmpeg calls this with a valid context and a list terminated by AV_PIX_FMT_NONE.
    unsafe {
        let wanted = device_api(ctx).map(HwApi::pixel_format);
        let mut first_software = ffi::AV_PIX_FMT_NONE;
        let mut p = formats;
        while *p != ffi::AV_PIX_FMT_NONE {
            if Some(*p) == wanted {
                return *p;
            }
            let desc = ffi::av_pix_fmt_desc_get(*p);
            if first_software == ffi::AV_PIX_FMT_NONE
                && !desc.is_null()
                && (*desc).flags & ffi::AV_PIX_FMT_FLAG_HWACCEL as u64 == 0
            {
                first_software = *p;
            }
            p = p.add(1);
        }
        first_software
    }
}

/// The API of the hardware device attached to `ctx`.
///
/// # Safety
/// `ctx` must be a valid codec context.
unsafe fn device_api(ctx: *const ffi::AVCodecContext) -> Option<HwApi> {
    // SAFETY: per the caller; hw_device_ctx, when set, is an AVBufferRef wrapping an
    // AVHWDeviceContext.
    unsafe {
        let device = (*ctx).hw_device_ctx;
        if device.is_null() {
            return None;
        }
        let device = (*device).data as *const ffi::AVHWDeviceContext;
        HwApi::from_device_type((*device).type_)
    }
}

/// FFmpeg's one-letter picture type: I, P, B, …
pub(crate) fn picture_type(t: ffi::AVPictureType) -> char {
    // SAFETY: av_get_picture_type_char accepts any value and returns a plain char.
    char::from(unsafe { ffi::av_get_picture_type_char(t) } as u8)
}

/// Names of the side data attached to a frame (R-37).
pub(crate) fn side_data_names(frame: &ffi::AVFrame) -> Vec<String> {
    (0..frame.nb_side_data as usize)
        .map(|i| {
            // SAFETY: side_data has nb_side_data valid entries; av_frame_side_data_name returns a
            // static string or NULL.
            unsafe {
                let sd = *frame.side_data.add(i);
                cstr_or(ffi::av_frame_side_data_name((*sd).type_), "unknown")
            }
        })
        .collect()
}
