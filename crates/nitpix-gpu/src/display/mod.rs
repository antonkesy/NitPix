//! Converting decoded frames for display, in two steps (D-62):
//!
//! 1. On the decode thread ([`DisplayConverter`]): code values → R'G'B' (YUV matrix and range)
//!    → relative linear light (the transfer's EOTF) → BT.2020 primaries. The result, and the
//!    normalized code values for channel views, go into two `Rgba16Float` textures.
//! 2. In the view shader (`crate::view`): exposure, tone mapping, BT.709 display primaries and
//!    sRGB encoding, so they change without re-decoding.
//!
//! Every step is explicit and named (rule 6). [`DisplayConversion`] records which matrix, range,
//! primaries and transfer were used, and which of them were assumed because the file left them
//! unset (D-34) or were overridden by the user (R-16).

mod converter;
pub mod reference;

pub use converter::{DisplayConverter, DisplayTexture};

use nitpix_core::colorimetry::{Mat3, convert_primaries, luminance_weights};
use nitpix_core::{ColorInfo, ColorRange, Matrix, PixelFormat, Primaries, Transfer};

/// How a frame's code values become linear light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per conversion step, each shown in the UI")]
pub struct DisplayConversion {
    /// `Identity` for RGB sources.
    pub matrix: Matrix,
    /// Quantization range of the code values.
    pub range: ColorRange,
    /// Source primaries.
    pub primaries: Primaries,
    /// Source transfer function.
    pub transfer: Transfer,
    /// The matrix was assumed (D-34) rather than tagged or overridden.
    pub matrix_assumed: bool,
    /// The range was assumed.
    pub range_assumed: bool,
    /// The primaries were assumed.
    pub primaries_assumed: bool,
    /// The transfer was assumed.
    pub transfer_assumed: bool,
}

impl DisplayConversion {
    /// The conversion for a frame with these tags. Unset tags are assumed (D-34): YUV is BT.709
    /// limited range with the BT.709/BT.1886 transfer; integer RGB is sRGB; float RGB is linear.
    #[must_use]
    pub const fn for_frame(format: PixelFormat, color: ColorInfo) -> Self {
        let rgb = !format.is_yuv() && !is_gray(format);
        let (matrix, matrix_assumed) = match (rgb, color.matrix) {
            (true, _) => (Matrix::Identity, false),
            (false, Matrix::Unspecified | Matrix::Identity) => (Matrix::Bt709, true),
            (false, m) => (m, false),
        };
        let (range, range_assumed) = match (rgb, color.range) {
            (true, _) => (ColorRange::Full, false),
            (false, ColorRange::Unspecified) => (ColorRange::Limited, true),
            (false, r) => (r, false),
        };
        let (primaries, primaries_assumed) = match color.primaries {
            Primaries::Unspecified => (Primaries::Bt709, true),
            p => (p, false),
        };
        let (transfer, transfer_assumed) = match color.transfer {
            Transfer::Unspecified if format.is_float() => (Transfer::Linear, true),
            Transfer::Unspecified if rgb => (Transfer::Srgb, true),
            Transfer::Unspecified => (Transfer::Bt709, true),
            t => (t, false),
        };
        Self { matrix, range, primaries, transfer, matrix_assumed, range_assumed, primaries_assumed, transfer_assumed }
    }

    /// Luma coefficients (Kr, Kb) of the YUV matrix. BT.2020 constant luminance uses the NCL
    /// equations (an approximation, flagged in the UI).
    #[must_use]
    pub const fn coefficients(self) -> (f32, f32) {
        match self.matrix {
            Matrix::Bt601 => (0.299, 0.114),
            Matrix::Bt2020Ncl | Matrix::Bt2020Cl => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        }
    }

    /// (offset, range) of luma and chroma code values at `bits`.
    #[must_use]
    pub fn code_ranges(self, bits: u8) -> ((f32, f32), (f32, f32)) {
        let scale = f32::from(1u16 << (bits - 8));
        let max = ((1u32 << bits) - 1) as f32;
        match self.range {
            ColorRange::Full => ((0.0, max), (f32::from(1u16 << (bits - 1)), max)),
            _ => ((16.0 * scale, 219.0 * scale), (128.0 * scale, 224.0 * scale)),
        }
    }

    /// Linear RGB in the source primaries → the BT.2020 working space.
    #[must_use]
    pub fn to_working(self) -> Mat3 {
        convert_primaries(self.primaries, Primaries::Bt2020)
    }

    /// Luminance weights of the source primaries.
    #[must_use]
    pub fn luminance_weights(self) -> [f32; 3] {
        luminance_weights(self.primaries)
    }

    /// Whether the transfer is PQ or HLG.
    #[must_use]
    pub const fn is_hdr(self) -> bool {
        nitpix_core::colorimetry::is_hdr(self.transfer)
    }

    /// e.g. "BT.709 limited · BT.709 primaries · BT.1886 (assumed: matrix, range)".
    #[must_use]
    pub fn describe(self) -> String {
        let matrix = match self.matrix {
            Matrix::Identity => "RGB",
            Matrix::Bt601 => "BT.601",
            Matrix::Bt2020Ncl => "BT.2020 NCL",
            Matrix::Bt2020Cl => "BT.2020 CL (as NCL)",
            _ => "BT.709",
        };
        let range = if self.range == ColorRange::Full { "full" } else { "limited" };
        let primaries = match self.primaries {
            Primaries::Bt601_625 => "BT.601-625",
            Primaries::Bt601_525 => "BT.601-525",
            Primaries::Bt2020 => "BT.2020",
            Primaries::DciP3 => "DCI-P3",
            Primaries::DisplayP3 => "Display P3",
            _ => "BT.709",
        };
        let transfer = match self.transfer {
            Transfer::Linear => "linear",
            Transfer::Srgb => "sRGB",
            Transfer::Gamma22 => "gamma 2.2",
            Transfer::Pq => "PQ",
            Transfer::Hlg => "HLG",
            _ => "BT.1886",
        };
        let assumed: Vec<&str> = [
            (self.matrix_assumed, "matrix"),
            (self.range_assumed, "range"),
            (self.primaries_assumed, "primaries"),
            (self.transfer_assumed, "transfer"),
        ]
        .into_iter()
        .filter_map(|(a, n)| a.then_some(n))
        .collect();
        let text = if self.matrix == Matrix::Identity {
            format!("RGB · {primaries} primaries · {transfer}")
        } else {
            format!("{matrix} {range} · {primaries} primaries · {transfer}")
        };
        if assumed.is_empty() { text } else { format!("{text} (assumed: {})", assumed.join(", ")) }
    }
}

const fn is_gray(format: PixelFormat) -> bool {
    matches!(format, PixelFormat::Gray8 | PixelFormat::Gray10 | PixelFormat::Gray12 | PixelFormat::Gray16)
}

/// The transfer as the shaders encode it (`color.wgsl`).
#[must_use]
pub const fn transfer_code(t: Transfer) -> u32 {
    match t {
        Transfer::Linear => 0,
        Transfer::Srgb => 2,
        Transfer::Gamma22 => 3,
        Transfer::Pq => 4,
        Transfer::Hlg => 5,
        Transfer::Bt709 | Transfer::Unspecified => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_16_unset_tags_are_assumed_and_reported() {
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P8, ColorInfo::default());
        assert_eq!(
            (c.matrix, c.range, c.primaries, c.transfer),
            (Matrix::Bt709, ColorRange::Limited, Primaries::Bt709, Transfer::Bt709)
        );
        assert_eq!(
            c.describe(),
            "BT.709 limited · BT.709 primaries · BT.1886 (assumed: matrix, range, primaries, transfer)"
        );
        let rgb = DisplayConversion::for_frame(PixelFormat::Rgba8, ColorInfo::default());
        assert_eq!(rgb.transfer, Transfer::Srgb);
        let exr = DisplayConversion::for_frame(PixelFormat::Rgba32F, ColorInfo::default());
        assert_eq!(exr.transfer, Transfer::Linear);
    }

    #[test]
    fn tags_are_used_when_present() {
        let color = ColorInfo {
            matrix: Matrix::Bt2020Ncl,
            range: ColorRange::Full,
            primaries: Primaries::Bt2020,
            transfer: Transfer::Pq,
            ..Default::default()
        };
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P10, color);
        assert_eq!(c.describe(), "BT.2020 NCL full · BT.2020 primaries · PQ");
        assert!(c.is_hdr());
        assert_eq!(c.code_ranges(10), ((0.0, 1023.0), (512.0, 1023.0)));
    }

    #[test]
    fn limited_range_scales_with_bit_depth() {
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P10, ColorInfo::default());
        assert_eq!(c.code_ranges(10), ((64.0, 876.0), (512.0, 896.0)));
        assert_eq!(c.code_ranges(8), ((16.0, 219.0), (128.0, 224.0)));
    }
}
