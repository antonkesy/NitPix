//! Color description of a frame. Every field has an explicit `Unspecified` value: NitPix never
//! guesses silently, a default is always applied as a named, logged step (rule 6, D-34).

/// Color primaries: the chromaticities of the RGB primaries and the white point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Primaries {
    /// Not tagged in the file.
    #[default]
    Unspecified,
    /// BT.709 (sRGB has the same primaries).
    Bt709,
    /// BT.601 625-line (BT.470 BG).
    Bt601_625,
    /// BT.601 525-line (SMPTE 170M).
    Bt601_525,
    /// BT.2020 / BT.2100.
    Bt2020,
    /// DCI-P3 (SMPTE 431-2).
    DciP3,
    /// Display P3 (SMPTE 432-1, D65).
    DisplayP3,
}

/// Transfer function (OETF/EOTF) of the coded values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Transfer {
    /// Not tagged in the file.
    #[default]
    Unspecified,
    /// BT.709 (displayed with BT.1886).
    Bt709,
    /// IEC 61966-2-1 sRGB.
    Srgb,
    /// SMPTE ST 2084.
    Pq,
    /// ARIB STD-B67.
    Hlg,
    /// Linear light.
    Linear,
    /// Pure gamma 2.2.
    Gamma22,
}

/// Matrix from RGB to the coded Y′CbCr.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Matrix {
    /// Not tagged in the file.
    #[default]
    Unspecified,
    /// RGB data; no YUV matrix applies.
    Identity,
    /// BT.709.
    Bt709,
    /// BT.601 (BT.470 BG and SMPTE 170M share it).
    Bt601,
    /// BT.2020 non-constant luminance.
    Bt2020Ncl,
    /// BT.2020 constant luminance.
    Bt2020Cl,
}

/// Quantization range of the coded values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ColorRange {
    /// Not tagged in the file.
    #[default]
    Unspecified,
    /// Studio / TV range (e.g. 16–235 for 8-bit luma).
    Limited,
    /// Full range (e.g. 0–255 for 8-bit).
    Full,
}

/// Position of chroma samples relative to luma, as in FFmpeg's `AVChromaLocation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChromaLocation {
    /// Not tagged in the file.
    #[default]
    Unspecified,
    /// Co-sited horizontally with the left luma sample, centred vertically (MPEG-2, H.264 4:2:0).
    Left,
    /// Centred between the luma samples (MPEG-1, JPEG).
    Center,
    /// Co-sited with the top-left luma sample (BT.2020 4:2:0).
    TopLeft,
    /// Co-sited vertically with the top luma row, centred horizontally.
    Top,
    /// Co-sited with the bottom-left luma sample.
    BottomLeft,
    /// Co-sited vertically with the bottom luma row, centred horizontally.
    Bottom,
}

/// The full color description of a frame or source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorInfo {
    /// RGB primaries and white point.
    pub primaries: Primaries,
    /// Transfer function.
    pub transfer: Transfer,
    /// Y′CbCr matrix, or [`Matrix::Identity`] for RGB.
    pub matrix: Matrix,
    /// Quantization range.
    pub range: ColorRange,
    /// Chroma siting, for subsampled formats.
    pub chroma_location: ChromaLocation,
}

impl ColorInfo {
    /// The GPU working space: linear light, BT.2020 primaries, full range RGB (D-03).
    pub const WORKING_RGB: Self = Self {
        primaries: Primaries::Bt2020,
        transfer: Transfer::Linear,
        matrix: Matrix::Identity,
        range: ColorRange::Full,
        chroma_location: ChromaLocation::Unspecified,
    };

    /// Whether the transfer is an HDR one (PQ or HLG).
    #[must_use]
    pub const fn is_hdr(self) -> bool {
        matches!(self.transfer, Transfer::Pq | Transfer::Hlg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_fully_unspecified() {
        let c = ColorInfo::default();
        assert_eq!(c.primaries, Primaries::Unspecified);
        assert_eq!(c.transfer, Transfer::Unspecified);
        assert_eq!(c.matrix, Matrix::Unspecified);
        assert_eq!(c.range, ColorRange::Unspecified);
        assert_eq!(c.chroma_location, ChromaLocation::Unspecified);
        assert!(!c.is_hdr());
    }

    #[test]
    fn hdr_transfers() {
        let pq = ColorInfo { transfer: Transfer::Pq, ..Default::default() };
        let hlg = ColorInfo { transfer: Transfer::Hlg, ..Default::default() };
        assert!(pq.is_hdr() && hlg.is_hdr());
        assert!(!ColorInfo::WORKING_RGB.is_hdr());
    }
}
