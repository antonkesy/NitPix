//! Color description of a frame. Every field has an explicit `Unspecified` value: NitPix never
//! guesses silently, a default is always applied as a named, logged step (rule 6, D-34).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Primaries {
    #[default]
    Unspecified,
    Bt709,
    /// BT.601 625-line (BT.470 BG).
    Bt601_625,
    /// BT.601 525-line (SMPTE 170M).
    Bt601_525,
    Bt2020,
    /// DCI-P3 (SMPTE 431-2).
    DciP3,
    /// Display P3 (SMPTE 432-1, D65).
    DisplayP3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Transfer {
    #[default]
    Unspecified,
    Bt709,
    Srgb,
    /// SMPTE ST 2084.
    Pq,
    /// ARIB STD-B67.
    Hlg,
    Linear,
    Gamma22,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Matrix {
    #[default]
    Unspecified,
    /// RGB data; no YUV matrix applies.
    Identity,
    Bt709,
    Bt601,
    Bt2020Ncl,
    Bt2020Cl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ColorRange {
    #[default]
    Unspecified,
    /// Studio / TV range (e.g. 16–235 for 8-bit luma).
    Limited,
    Full,
}

/// Position of chroma samples relative to luma, as in FFmpeg's `AVChromaLocation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChromaLocation {
    #[default]
    Unspecified,
    Left,
    Center,
    TopLeft,
    Top,
    BottomLeft,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorInfo {
    pub primaries: Primaries,
    pub transfer: Transfer,
    pub matrix: Matrix,
    pub range: ColorRange,
    pub chroma_location: ChromaLocation,
}

impl ColorInfo {
    /// The GPU working space: linear light, BT.2020 primaries, full range RGB (D-03).
    pub const WORKING_RGB: ColorInfo = ColorInfo {
        primaries: Primaries::Bt2020,
        transfer: Transfer::Linear,
        matrix: Matrix::Identity,
        range: ColorRange::Full,
        chroma_location: ChromaLocation::Unspecified,
    };

    pub fn is_hdr(&self) -> bool {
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
