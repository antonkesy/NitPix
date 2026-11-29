//! Pixel formats and their memory layout.
//!
//! CPU layout conventions (they match FFmpeg's little-endian formats, so decoded planes can be
//! used without repacking):
//! - Samples wider than 8 bits are stored as little-endian `u16`.
//! - Planar YUV/gray formats with 10 or 12 bits are LSB-aligned (`yuv420p10le`).
//! - `P010` is MSB-aligned: the 10 significant bits sit in the top of each `u16`.
//! - `Rgba16F` and `Rgba32F` store IEEE half / single floats.

use std::fmt;

/// A frame's sample layout; see the module docs for the byte conventions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PixelFormat {
    /// 8-bit gray.
    Gray8,
    /// 10-bit gray, LSB-aligned in `u16`.
    Gray10,
    /// 12-bit gray, LSB-aligned in `u16`.
    Gray12,
    /// 16-bit gray.
    Gray16,
    /// 8-bit planar 4:2:0.
    Yuv420P8,
    /// 8-bit planar 4:2:2.
    Yuv422P8,
    /// 8-bit planar 4:4:4.
    Yuv444P8,
    /// 10-bit planar 4:2:0, LSB-aligned in `u16`.
    Yuv420P10,
    /// 10-bit planar 4:2:2, LSB-aligned in `u16`.
    Yuv422P10,
    /// 10-bit planar 4:4:4, LSB-aligned in `u16`.
    Yuv444P10,
    /// 12-bit planar 4:2:0, LSB-aligned in `u16`.
    Yuv420P12,
    /// 12-bit planar 4:2:2, LSB-aligned in `u16`.
    Yuv422P12,
    /// 12-bit planar 4:4:4, LSB-aligned in `u16`.
    Yuv444P12,
    /// 8-bit 4:2:0, Y plane plus interleaved UV plane.
    Nv12,
    /// 10-bit 4:2:0, Y plane plus interleaved UV plane, MSB-aligned in `u16`.
    P010,
    /// 8-bit packed RGB.
    Rgb8,
    /// 8-bit packed RGBA.
    Rgba8,
    /// 16-bit packed RGB.
    Rgb16,
    /// 16-bit packed RGBA.
    Rgba16,
    /// Half-float packed RGBA.
    Rgba16F,
    /// Single-float packed RGBA.
    Rgba32F,
}

/// How one plane of a format is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneLayout {
    /// Interleaved components per sample position (1 for Y, 2 for NV12's UV, 4 for RGBA).
    pub components: u8,
    /// log2 of the horizontal subsampling of this plane.
    pub shift_x: u8,
    /// log2 of the vertical subsampling of this plane.
    pub shift_y: u8,
}

impl PlaneLayout {
    /// Size in samples of this plane of a frame `width × height` pixels.
    #[must_use]
    pub const fn size(self, width: u32, height: u32) -> (u32, u32) {
        (width.div_ceil(1 << self.shift_x), height.div_ceil(1 << self.shift_y))
    }
}

const LUMA: PlaneLayout = PlaneLayout { components: 1, shift_x: 0, shift_y: 0 };
const fn chroma(components: u8, shift_x: u8, shift_y: u8) -> PlaneLayout {
    PlaneLayout { components, shift_x, shift_y }
}
const fn packed(components: u8) -> PlaneLayout {
    PlaneLayout { components, shift_x: 0, shift_y: 0 }
}

impl PixelFormat {
    /// Every format, in declaration order.
    pub const ALL: [Self; 21] = [
        Self::Gray8,
        Self::Gray10,
        Self::Gray12,
        Self::Gray16,
        Self::Yuv420P8,
        Self::Yuv422P8,
        Self::Yuv444P8,
        Self::Yuv420P10,
        Self::Yuv422P10,
        Self::Yuv444P10,
        Self::Yuv420P12,
        Self::Yuv422P12,
        Self::Yuv444P12,
        Self::Nv12,
        Self::P010,
        Self::Rgb8,
        Self::Rgba8,
        Self::Rgb16,
        Self::Rgba16,
        Self::Rgba16F,
        Self::Rgba32F,
    ];

    /// Significant bits per component.
    #[must_use]
    pub const fn bit_depth(self) -> u8 {
        use PixelFormat::{
            Gray8, Gray10, Gray12, Gray16, Nv12, P010, Rgb8, Rgb16, Rgba8, Rgba16, Rgba16F, Rgba32F, Yuv420P8,
            Yuv420P10, Yuv420P12, Yuv422P8, Yuv422P10, Yuv422P12, Yuv444P8, Yuv444P10, Yuv444P12,
        };
        match self {
            Gray8 | Yuv420P8 | Yuv422P8 | Yuv444P8 | Nv12 | Rgb8 | Rgba8 => 8,
            Gray10 | Yuv420P10 | Yuv422P10 | Yuv444P10 | P010 => 10,
            Gray12 | Yuv420P12 | Yuv422P12 | Yuv444P12 => 12,
            Gray16 | Rgb16 | Rgba16 | Rgba16F => 16,
            Rgba32F => 32,
        }
    }

    /// Bytes used to store one component.
    #[must_use]
    pub const fn sample_bytes(self) -> usize {
        match self {
            Self::Rgba32F => 4,
            f if f.bit_depth() > 8 => 2,
            _ => 1,
        }
    }

    /// Whether samples are floating point.
    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::Rgba16F | Self::Rgba32F)
    }

    /// Whether the format is Y′CbCr (planar or semi-planar).
    #[must_use]
    pub const fn is_yuv(self) -> bool {
        use PixelFormat::{
            Nv12, P010, Yuv420P8, Yuv420P10, Yuv420P12, Yuv422P8, Yuv422P10, Yuv422P12, Yuv444P8, Yuv444P10, Yuv444P12,
        };
        matches!(
            self,
            Yuv420P8
                | Yuv422P8
                | Yuv444P8
                | Yuv420P10
                | Yuv422P10
                | Yuv444P10
                | Yuv420P12
                | Yuv422P12
                | Yuv444P12
                | Nv12
                | P010
        )
    }

    /// Whether the format has an alpha channel.
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        matches!(self, Self::Rgba8 | Self::Rgba16 | Self::Rgba16F | Self::Rgba32F)
    }

    /// Layout of each plane, in plane order (Y, U, V / Y, UV / packed RGB(A) / gray).
    #[must_use]
    pub const fn planes(self) -> &'static [PlaneLayout] {
        use PixelFormat::{
            Gray8, Gray10, Gray12, Gray16, Nv12, P010, Rgb8, Rgb16, Rgba8, Rgba16, Rgba16F, Rgba32F, Yuv420P8,
            Yuv420P10, Yuv420P12, Yuv422P8, Yuv422P10, Yuv422P12, Yuv444P8, Yuv444P10, Yuv444P12,
        };
        const P420: [PlaneLayout; 3] = [LUMA, chroma(1, 1, 1), chroma(1, 1, 1)];
        const P422: [PlaneLayout; 3] = [LUMA, chroma(1, 1, 0), chroma(1, 1, 0)];
        const P444: [PlaneLayout; 3] = [LUMA, chroma(1, 0, 0), chroma(1, 0, 0)];
        const SEMI420: [PlaneLayout; 2] = [LUMA, chroma(2, 1, 1)];
        const GRAY: [PlaneLayout; 1] = [LUMA];
        const RGB: [PlaneLayout; 1] = [packed(3)];
        const RGBA: [PlaneLayout; 1] = [packed(4)];
        match self {
            Gray8 | Gray10 | Gray12 | Gray16 => &GRAY,
            Yuv420P8 | Yuv420P10 | Yuv420P12 => &P420,
            Yuv422P8 | Yuv422P10 | Yuv422P12 => &P422,
            Yuv444P8 | Yuv444P10 | Yuv444P12 => &P444,
            Nv12 | P010 => &SEMI420,
            Rgb8 | Rgb16 => &RGB,
            Rgba8 | Rgba16 | Rgba16F | Rgba32F => &RGBA,
        }
    }

    /// Size of `plane` in sample positions for a `width` × `height` frame. Subsampled planes
    /// round up, as FFmpeg does for odd sizes.
    #[must_use]
    pub fn plane_size(self, plane: usize, width: u32, height: u32) -> Option<(u32, u32)> {
        Some(self.planes().get(plane)?.size(width, height))
    }

    /// Smallest valid stride in bytes for `plane` of a frame `width` pixels wide.
    #[must_use]
    pub fn min_stride(self, plane: usize, width: u32) -> Option<usize> {
        let layout = self.planes().get(plane)?;
        let (w, _) = self.plane_size(plane, width, 1)?;
        Some(w as usize * usize::from(layout.components) * self.sample_bytes())
    }
}

impl fmt::Display for PixelFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_depth_and_sample_bytes() {
        assert_eq!(PixelFormat::Yuv420P8.bit_depth(), 8);
        assert_eq!(PixelFormat::Yuv420P8.sample_bytes(), 1);
        assert_eq!(PixelFormat::Yuv422P10.bit_depth(), 10);
        assert_eq!(PixelFormat::Yuv422P10.sample_bytes(), 2);
        assert_eq!(PixelFormat::P010.sample_bytes(), 2);
        assert_eq!(PixelFormat::Rgba16F.sample_bytes(), 2);
        assert_eq!(PixelFormat::Rgba32F.sample_bytes(), 4);
    }

    #[test]
    fn plane_sizes_round_up_for_odd_dimensions() {
        let f = PixelFormat::Yuv420P10;
        assert_eq!(f.plane_size(0, 1921, 1081), Some((1921, 1081)));
        assert_eq!(f.plane_size(1, 1921, 1081), Some((961, 541)));
        assert_eq!(f.plane_size(3, 1921, 1081), None);
        assert_eq!(PixelFormat::Yuv422P8.plane_size(2, 1920, 1080), Some((960, 1080)));
        assert_eq!(PixelFormat::Yuv444P12.plane_size(1, 1920, 1080), Some((1920, 1080)));
    }

    #[test]
    fn min_strides() {
        assert_eq!(PixelFormat::Yuv420P8.min_stride(1, 1920), Some(960));
        assert_eq!(PixelFormat::Yuv420P10.min_stride(0, 1920), Some(3840));
        // NV12/P010: the UV plane interleaves two components per chroma sample.
        assert_eq!(PixelFormat::Nv12.min_stride(1, 1920), Some(1920));
        assert_eq!(PixelFormat::P010.min_stride(1, 1920), Some(3840));
        assert_eq!(PixelFormat::Rgba16F.min_stride(0, 100), Some(800));
    }

    #[test]
    fn classification_is_consistent() {
        for f in PixelFormat::ALL {
            assert!(!f.planes().is_empty(), "{f}");
            if f.is_float() {
                assert!(!f.is_yuv(), "{f}");
            }
            if f.is_yuv() {
                assert!(f.planes().len() >= 2, "{f}");
                assert!(!f.has_alpha(), "{f}");
            }
        }
    }
}
