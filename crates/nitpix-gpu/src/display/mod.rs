//! Converting decoded frames to display RGB.
//!
//! The conversion is an explicit, named step (rule 6). [`DisplayConversion`] records which YUV
//! matrix and range were used, and whether they came from the file or were assumed because the
//! file left them unset (D-34). Until M3 there is no transfer function or tone mapping: code
//! values go through the matrix only, so HDR content looks washed out.

mod converter;
pub mod reference;

pub use converter::{DisplayConverter, DisplayTexture};

use nitpix_core::{ColorInfo, ColorRange, Matrix, PixelFormat};

/// How a frame's code values become display RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayConversion {
    /// `Identity` for RGB sources.
    pub matrix: Matrix,
    pub range: ColorRange,
    /// The file didn't say; BT.709 was assumed (D-34).
    pub matrix_assumed: bool,
    /// The file didn't say; limited range was assumed (D-34).
    pub range_assumed: bool,
}

impl DisplayConversion {
    /// The conversion for a frame with these tags. Unset tags on YUV become BT.709 / limited range.
    pub fn for_frame(format: PixelFormat, color: &ColorInfo) -> Self {
        if !format.is_yuv()
            && !matches!(format, PixelFormat::Gray8 | PixelFormat::Gray10 | PixelFormat::Gray12 | PixelFormat::Gray16)
        {
            return Self {
                matrix: Matrix::Identity,
                range: ColorRange::Full,
                matrix_assumed: false,
                range_assumed: false,
            };
        }
        let (matrix, matrix_assumed) = match color.matrix {
            Matrix::Unspecified | Matrix::Identity => (Matrix::Bt709, true),
            m => (m, false),
        };
        let (range, range_assumed) = match color.range {
            ColorRange::Unspecified => (ColorRange::Limited, true),
            r => (r, false),
        };
        Self { matrix, range, matrix_assumed, range_assumed }
    }

    /// Luma coefficients (Kr, Kb). BT.2020 constant luminance uses the NCL equations (an
    /// approximation, flagged in the UI).
    pub fn coefficients(&self) -> (f32, f32) {
        match self.matrix {
            Matrix::Bt601 => (0.299, 0.114),
            Matrix::Bt2020Ncl | Matrix::Bt2020Cl => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        }
    }

    /// (offset, range) of luma and chroma code values at `bits`.
    pub fn code_ranges(&self, bits: u8) -> ((f32, f32), (f32, f32)) {
        let scale = f32::from(1u16 << (bits - 8));
        let max = ((1u32 << bits) - 1) as f32;
        match self.range {
            ColorRange::Full => ((0.0, max), (f32::from(1u16 << (bits - 1)), max)),
            _ => ((16.0 * scale, 219.0 * scale), (128.0 * scale, 224.0 * scale)),
        }
    }

    /// e.g. "BT.709 limited (assumed)".
    pub fn describe(&self) -> String {
        let matrix = match self.matrix {
            Matrix::Identity => return "RGB".into(),
            Matrix::Bt601 => "BT.601",
            Matrix::Bt2020Ncl => "BT.2020 NCL",
            Matrix::Bt2020Cl => "BT.2020 CL (as NCL)",
            _ => "BT.709",
        };
        let range = if self.range == ColorRange::Full { "full" } else { "limited" };
        let assumed = match (self.matrix_assumed, self.range_assumed) {
            (true, true) => " (matrix and range assumed)",
            (true, false) => " (matrix assumed)",
            (false, true) => " (range assumed)",
            (false, false) => "",
        };
        format!("{matrix} {range}{assumed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_10_unset_tags_fall_back_to_bt709_limited() {
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P8, &ColorInfo::default());
        assert_eq!((c.matrix, c.range), (Matrix::Bt709, ColorRange::Limited));
        assert!(c.matrix_assumed && c.range_assumed);
        assert_eq!(c.describe(), "BT.709 limited (matrix and range assumed)");
    }

    #[test]
    fn tags_are_used_when_present() {
        let color = ColorInfo { matrix: Matrix::Bt2020Ncl, range: ColorRange::Full, ..Default::default() };
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P10, &color);
        assert_eq!(c.describe(), "BT.2020 NCL full");
        assert_eq!(c.code_ranges(10), ((0.0, 1023.0), (512.0, 1023.0)));
    }

    #[test]
    fn limited_range_scales_with_bit_depth() {
        let c = DisplayConversion::for_frame(PixelFormat::Yuv420P10, &ColorInfo::default());
        assert_eq!(c.code_ranges(10), ((64.0, 876.0), (512.0, 896.0)));
        assert_eq!(c.code_ranges(8), ((16.0, 219.0), (128.0, 224.0)));
    }

    #[test]
    fn rgb_sources_need_no_matrix() {
        let c = DisplayConversion::for_frame(PixelFormat::Rgba16F, &ColorInfo::default());
        assert_eq!(c.matrix, Matrix::Identity);
        assert_eq!(c.describe(), "RGB");
    }
}
