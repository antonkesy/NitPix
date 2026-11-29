//! Mapping FFmpeg's pixel formats and color tags to NitPix types, and copying decoded frames out.
//!
//! Every mapping is a plain relabel of the same values. Nothing here converts pixels (rule 6): a
//! format NitPix has no layout for is an error, not a silent conversion.

use std::ffi::CStr;

use nitpix_core::{
    ChromaLocation, ColorInfo, ColorRange, Frame, FrameInfo, FrameStorage, Matrix, PixelFormat, Plane, Primaries,
    Timestamp, Transfer,
};
use rsmpeg::ffi;

use crate::Error;

/// The NitPix format for an FFmpeg pixel format. The `yuvj*` formats are full-range variants of
/// the same layout, so they also return the range they imply.
pub(crate) const fn pixel_format(fmt: ffi::AVPixelFormat) -> Option<(PixelFormat, Option<ColorRange>)> {
    use PixelFormat as P;
    let full = Some(ColorRange::Full);
    Some(match fmt {
        ffi::AV_PIX_FMT_GRAY8 => (P::Gray8, None),
        ffi::AV_PIX_FMT_GRAY10LE => (P::Gray10, None),
        ffi::AV_PIX_FMT_GRAY12LE => (P::Gray12, None),
        ffi::AV_PIX_FMT_GRAY16LE => (P::Gray16, None),
        ffi::AV_PIX_FMT_YUV420P => (P::Yuv420P8, None),
        ffi::AV_PIX_FMT_YUVJ420P => (P::Yuv420P8, full),
        ffi::AV_PIX_FMT_YUV422P => (P::Yuv422P8, None),
        ffi::AV_PIX_FMT_YUVJ422P => (P::Yuv422P8, full),
        ffi::AV_PIX_FMT_YUV444P => (P::Yuv444P8, None),
        ffi::AV_PIX_FMT_YUVJ444P => (P::Yuv444P8, full),
        ffi::AV_PIX_FMT_YUV420P10LE => (P::Yuv420P10, None),
        ffi::AV_PIX_FMT_YUV422P10LE => (P::Yuv422P10, None),
        ffi::AV_PIX_FMT_YUV444P10LE => (P::Yuv444P10, None),
        ffi::AV_PIX_FMT_YUV420P12LE => (P::Yuv420P12, None),
        ffi::AV_PIX_FMT_YUV422P12LE => (P::Yuv422P12, None),
        ffi::AV_PIX_FMT_YUV444P12LE => (P::Yuv444P12, None),
        ffi::AV_PIX_FMT_NV12 => (P::Nv12, None),
        ffi::AV_PIX_FMT_P010LE => (P::P010, None),
        ffi::AV_PIX_FMT_RGB24 => (P::Rgb8, None),
        ffi::AV_PIX_FMT_RGBA => (P::Rgba8, None),
        ffi::AV_PIX_FMT_RGB48LE => (P::Rgb16, None),
        ffi::AV_PIX_FMT_RGBA64LE => (P::Rgba16, None),
        ffi::AV_PIX_FMT_RGBAF16LE => (P::Rgba16F, None),
        ffi::AV_PIX_FMT_RGBAF32LE => (P::Rgba32F, None),
        _ => return None,
    })
}

/// The FFmpeg pixel format with the same layout as `format` (for raw video input).
pub(crate) const fn av_pixel_format(format: PixelFormat) -> ffi::AVPixelFormat {
    use PixelFormat as P;
    match format {
        P::Gray8 => ffi::AV_PIX_FMT_GRAY8,
        P::Gray10 => ffi::AV_PIX_FMT_GRAY10LE,
        P::Gray12 => ffi::AV_PIX_FMT_GRAY12LE,
        P::Gray16 => ffi::AV_PIX_FMT_GRAY16LE,
        P::Yuv420P8 => ffi::AV_PIX_FMT_YUV420P,
        P::Yuv422P8 => ffi::AV_PIX_FMT_YUV422P,
        P::Yuv444P8 => ffi::AV_PIX_FMT_YUV444P,
        P::Yuv420P10 => ffi::AV_PIX_FMT_YUV420P10LE,
        P::Yuv422P10 => ffi::AV_PIX_FMT_YUV422P10LE,
        P::Yuv444P10 => ffi::AV_PIX_FMT_YUV444P10LE,
        P::Yuv420P12 => ffi::AV_PIX_FMT_YUV420P12LE,
        P::Yuv422P12 => ffi::AV_PIX_FMT_YUV422P12LE,
        P::Yuv444P12 => ffi::AV_PIX_FMT_YUV444P12LE,
        P::Nv12 => ffi::AV_PIX_FMT_NV12,
        P::P010 => ffi::AV_PIX_FMT_P010LE,
        P::Rgb8 => ffi::AV_PIX_FMT_RGB24,
        P::Rgba8 => ffi::AV_PIX_FMT_RGBA,
        P::Rgb16 => ffi::AV_PIX_FMT_RGB48LE,
        P::Rgba16 => ffi::AV_PIX_FMT_RGBA64LE,
        P::Rgba16F => ffi::AV_PIX_FMT_RGBAF16LE,
        P::Rgba32F => ffi::AV_PIX_FMT_RGBAF32LE,
    }
}

pub(crate) const fn primaries(p: ffi::AVColorPrimaries) -> Primaries {
    match p {
        ffi::AVCOL_PRI_BT709 => Primaries::Bt709,
        ffi::AVCOL_PRI_BT470BG => Primaries::Bt601_625,
        ffi::AVCOL_PRI_SMPTE170M | ffi::AVCOL_PRI_SMPTE240M => Primaries::Bt601_525,
        ffi::AVCOL_PRI_BT2020 => Primaries::Bt2020,
        ffi::AVCOL_PRI_SMPTE431 => Primaries::DciP3,
        ffi::AVCOL_PRI_SMPTE432 => Primaries::DisplayP3,
        _ => Primaries::Unspecified,
    }
}

pub(crate) const fn transfer(t: ffi::AVColorTransferCharacteristic) -> Transfer {
    match t {
        // BT.601 and BT.2020 (10/12-bit) specify the same curve as BT.709.
        ffi::AVCOL_TRC_BT709 | ffi::AVCOL_TRC_SMPTE170M | ffi::AVCOL_TRC_BT2020_10 | ffi::AVCOL_TRC_BT2020_12 => {
            Transfer::Bt709
        }
        ffi::AVCOL_TRC_IEC61966_2_1 => Transfer::Srgb,
        ffi::AVCOL_TRC_SMPTE2084 => Transfer::Pq,
        ffi::AVCOL_TRC_ARIB_STD_B67 => Transfer::Hlg,
        ffi::AVCOL_TRC_LINEAR => Transfer::Linear,
        ffi::AVCOL_TRC_GAMMA22 => Transfer::Gamma22,
        _ => Transfer::Unspecified,
    }
}

pub(crate) const fn matrix(m: ffi::AVColorSpace) -> Matrix {
    match m {
        ffi::AVCOL_SPC_RGB => Matrix::Identity,
        ffi::AVCOL_SPC_BT709 => Matrix::Bt709,
        ffi::AVCOL_SPC_BT470BG | ffi::AVCOL_SPC_SMPTE170M => Matrix::Bt601,
        ffi::AVCOL_SPC_BT2020_NCL => Matrix::Bt2020Ncl,
        ffi::AVCOL_SPC_BT2020_CL => Matrix::Bt2020Cl,
        _ => Matrix::Unspecified,
    }
}

pub(crate) const fn range(r: ffi::AVColorRange) -> ColorRange {
    match r {
        ffi::AVCOL_RANGE_MPEG => ColorRange::Limited,
        ffi::AVCOL_RANGE_JPEG => ColorRange::Full,
        _ => ColorRange::Unspecified,
    }
}

pub(crate) const fn chroma_location(c: ffi::AVChromaLocation) -> ChromaLocation {
    match c {
        ffi::AVCHROMA_LOC_LEFT => ChromaLocation::Left,
        ffi::AVCHROMA_LOC_CENTER => ChromaLocation::Center,
        ffi::AVCHROMA_LOC_TOPLEFT => ChromaLocation::TopLeft,
        ffi::AVCHROMA_LOC_TOP => ChromaLocation::Top,
        ffi::AVCHROMA_LOC_BOTTOMLEFT => ChromaLocation::BottomLeft,
        ffi::AVCHROMA_LOC_BOTTOM => ChromaLocation::Bottom,
        _ => ChromaLocation::Unspecified,
    }
}

/// FFmpeg's name for a pixel format, e.g. `yuv420p10le`.
pub(crate) fn pixel_format_name(fmt: ffi::AVPixelFormat) -> String {
    // SAFETY: av_get_pix_fmt_name returns a static string or NULL for unknown formats.
    let name = unsafe { ffi::av_get_pix_fmt_name(fmt) };
    cstr_or(name, "none")
}

/// Turns a static C string from FFmpeg into a String, or `default` for NULL.
pub(crate) fn cstr_or(ptr: *const std::os::raw::c_char, default: &str) -> String {
    if ptr.is_null() {
        default.to_owned()
    } else {
        // SAFETY: non-null strings returned by FFmpeg's name functions are static and NUL-terminated.
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

/// Copies a decoded CPU frame into a NitPix [`Frame`] with tightly packed planes, at native bit
/// depth. The frame's own color tags are kept; `yuvj*` formats set full range.
pub(crate) fn to_frame(av: &ffi::AVFrame, pts: Timestamp) -> Result<Frame, Error> {
    let (format, implied_range) =
        pixel_format(av.format).ok_or_else(|| Error::UnsupportedPixelFormat(pixel_format_name(av.format)))?;
    let (width, height) = (super::dim(av.width), super::dim(av.height));
    let mut color = frame_color(av);
    if let Some(r) = implied_range {
        color.range = r;
    }

    let mut planes = Vec::with_capacity(format.planes().len());
    for i in 0..format.planes().len() {
        let (_, rows) = format.plane_size(i, width, height).unwrap_or_default();
        let row_bytes = format.min_stride(i, width).unwrap_or_default();
        let linesize = usize::try_from(av.linesize[i]).unwrap_or(0);
        if av.data[i].is_null() || linesize < row_bytes {
            return Err(Error::Decode(format!("plane {i} of a {format} frame has linesize {}", av.linesize[i])));
        }
        let rows = rows as usize;
        // The last row needs only its own bytes.
        let len = rows.checked_sub(1).map_or(0, |last| last * linesize + row_bytes);
        // SAFETY: for a decoded frame of this format and size, FFmpeg guarantees data[i] points
        // to `rows` rows of `linesize` bytes (linesize >= row_bytes was checked above, and
        // decoders never use negative linesizes).
        let plane = unsafe { std::slice::from_raw_parts(av.data[i], len) };
        let mut data = Vec::with_capacity(row_bytes * rows);
        for y in 0..rows {
            data.extend_from_slice(&plane[y * linesize..y * linesize + row_bytes]);
        }
        planes.push(Plane::new(data, row_bytes));
    }
    let info = FrameInfo { width, height, format, color };
    Ok(Frame::new(pts, info, FrameStorage::Cpu(planes))?)
}

pub(crate) const fn frame_color(av: &ffi::AVFrame) -> ColorInfo {
    ColorInfo {
        primaries: primaries(av.color_primaries),
        transfer: transfer(av.color_trc),
        matrix: matrix(av.colorspace),
        range: range(av.color_range),
        chroma_location: chroma_location(av.chroma_location),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_nitpix_format_round_trips_through_ffmpeg() {
        for format in PixelFormat::ALL {
            let av = av_pixel_format(format);
            assert_eq!(pixel_format(av).map(|(f, _)| f), Some(format), "{format}");
        }
    }

    #[test]
    fn full_range_jpeg_formats_imply_full_range() {
        assert_eq!(pixel_format(ffi::AV_PIX_FMT_YUVJ420P), Some((PixelFormat::Yuv420P8, Some(ColorRange::Full))));
        assert_eq!(pixel_format(ffi::AV_PIX_FMT_YUV420P), Some((PixelFormat::Yuv420P8, None)));
    }

    #[test]
    fn unsupported_formats_are_reported_not_converted() {
        assert_eq!(pixel_format(ffi::AV_PIX_FMT_Y210LE), None);
        assert_eq!(pixel_format_name(ffi::AV_PIX_FMT_Y210LE), "y210le");
    }

    #[test]
    fn color_tags_map() {
        assert_eq!(primaries(ffi::AVCOL_PRI_BT2020), Primaries::Bt2020);
        assert_eq!(transfer(ffi::AVCOL_TRC_SMPTE2084), Transfer::Pq);
        assert_eq!(transfer(ffi::AVCOL_TRC_UNSPECIFIED), Transfer::Unspecified);
        assert_eq!(matrix(ffi::AVCOL_SPC_BT2020_NCL), Matrix::Bt2020Ncl);
        assert_eq!(range(ffi::AVCOL_RANGE_MPEG), ColorRange::Limited);
        assert_eq!(chroma_location(ffi::AVCHROMA_LOC_LEFT), ChromaLocation::Left);
    }
}
