//! Color math shared by the GPU shaders' CPU references and the inspector (R-15, R-38).
//!
//! Linear light is "relative": 1.0 is reference white. For SDR transfers that is the display's
//! peak white (100 cd/m²); for PQ and HLG it is the BT.2408 HDR reference white of 203 cd/m², so
//! an SDR and an HDR source of the same scene land at similar values (D-62).
//!
//! The shaders in `nitpix-gpu/shaders/` implement the same functions in WGSL; keep them in step.

use crate::color::{Primaries, Transfer};

/// cd/m² of relative 1.0 for SDR transfers.
pub const SDR_WHITE_NITS: f32 = 100.0;
/// cd/m² of relative 1.0 for PQ and HLG (BT.2408 reference white).
pub const HDR_WHITE_NITS: f32 = 203.0;
/// Nominal peak of HLG displays (BT.2100 reference: 1000 cd/m², system gamma 1.2).
pub const HLG_PEAK_NITS: f32 = 1000.0;

/// `v` in [0, 1] (clamped) as an 8-bit code value, rounded. NaN gives 0.
#[must_use]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=255 first")]
pub fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A 3×3 matrix, row-major, applied to column vectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3(pub [[f32; 3]; 3]);

impl Mat3 {
    /// The identity matrix.
    pub const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// `self · v`.
    #[must_use]
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        std::array::from_fn(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
    }

    /// The product `self · other`.
    #[must_use]
    pub fn mul(&self, other: &Self) -> Self {
        let (a, b) = (&self.0, &other.0);
        Self(std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum())))
    }

    /// The inverse matrix (the matrices used here are never singular).
    #[must_use]
    pub fn inverse(&self) -> Self {
        let m = &self.0;
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        let c = |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
        Self([
            [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
            [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
            [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
        ])
    }
}

/// Chromaticities (x, y) of red, green, blue and white.
const fn chromaticities(p: Primaries) -> [[f32; 2]; 4] {
    const D65: [f32; 2] = [0.3127, 0.3290];
    match p {
        Primaries::Bt601_625 => [[0.640, 0.330], [0.290, 0.600], [0.150, 0.060], D65],
        Primaries::Bt601_525 => [[0.630, 0.340], [0.310, 0.595], [0.155, 0.070], D65],
        Primaries::Bt2020 => [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], D65],
        Primaries::DciP3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.314, 0.351]],
        Primaries::DisplayP3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], D65],
        // BT.709 and unset (assumed BT.709, D-34).
        Primaries::Bt709 | Primaries::Unspecified => [[0.640, 0.330], [0.300, 0.600], [0.150, 0.060], D65],
    }
}

/// RGB (in `p`) to CIE XYZ, white mapping to Y = 1.
#[must_use]
pub fn rgb_to_xyz(p: Primaries) -> Mat3 {
    let [r, g, b, w] = chromaticities(p);
    let xyz = |c: [f32; 2]| [c[0] / c[1], 1.0, (1.0 - c[0] - c[1]) / c[1]];
    let (r, g, b, w) = (xyz(r), xyz(g), xyz(b), xyz(w));
    let m = Mat3([[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]]);
    let s = m.inverse().apply(w);
    Mat3(std::array::from_fn(|row| std::array::from_fn(|col| m.0[row][col] * s[col])))
}

/// Linear RGB in `from` primaries to linear RGB in `to` primaries (no chromatic adaptation; all
/// primaries but DCI-P3 share D65).
#[must_use]
pub fn convert_primaries(from: Primaries, to: Primaries) -> Mat3 {
    rgb_to_xyz(to).inverse().mul(&rgb_to_xyz(from))
}

/// Luminance weights of linear RGB in `p` (the Y row of RGB→XYZ).
#[must_use]
pub fn luminance_weights(p: Primaries) -> [f32; 3] {
    rgb_to_xyz(p).0[1]
}

/// Whether the transfer is HDR (PQ or HLG): reference white 203 cd/m² and tone mapping.
#[must_use]
pub const fn is_hdr(t: Transfer) -> bool {
    matches!(t, Transfer::Pq | Transfer::Hlg)
}

/// cd/m² of relative 1.0 for this transfer.
#[must_use]
pub const fn white_nits(t: Transfer) -> f32 {
    if is_hdr(t) { HDR_WHITE_NITS } else { SDR_WHITE_NITS }
}

/// PQ (SMPTE ST 2084) EOTF: code value 0..1 to cd/m².
#[must_use]
pub fn pq_eotf(v: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    // Codes above 1 (beyond 10000 cd/m²) would make the denominator negative.
    let p = v.clamp(0.0, 1.0).powf(1.0 / M2);
    10000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
}

/// HLG inverse OETF: code value 0..1 to scene-linear 0..1.
#[must_use]
pub fn hlg_inverse_oetf(v: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let v = v.max(0.0);
    if v <= 0.5 { v * v / 3.0 } else { (((v - C) / A).exp() + B) / 12.0 }
}

/// sRGB EOTF (piecewise).
#[must_use]
pub fn srgb_eotf(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// sRGB OETF: linear 0..1 to code value, for the display.
#[must_use]
pub fn srgb_oetf(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

/// Normalized code values (0..1) to relative linear light in the same primaries (D-62).
///
/// SDR BT.709 video uses the BT.1886 display EOTF (gamma 2.4); HLG applies its OOTF for a
/// 1000 cd/m² display, which needs the luminance weights of the primaries.
pub fn linearize(t: Transfer, rgb: [f32; 3], weights: [f32; 3]) -> [f32; 3] {
    match t {
        Transfer::Linear => rgb,
        Transfer::Gamma22 => rgb.map(|v| v.max(0.0).powf(2.2)),
        Transfer::Srgb => rgb.map(srgb_eotf),
        Transfer::Pq => rgb.map(|v| pq_eotf(v) / HDR_WHITE_NITS),
        Transfer::Hlg => {
            let scene = rgb.map(hlg_inverse_oetf);
            let ys = weights[0] * scene[0] + weights[1] * scene[1] + weights[2] * scene[2];
            // Fd = Lw * Ys^(gamma - 1) * E, with gamma 1.2 at Lw = 1000.
            let gain = HLG_PEAK_NITS * ys.max(1e-6).powf(0.2) / HDR_WHITE_NITS;
            scene.map(|e| e * gain)
        }
        // BT.709 and unset (assumed BT.709 on YUV; RGB sources resolve to sRGB before this).
        Transfer::Bt709 | Transfer::Unspecified => rgb.map(|v| v.max(0.0).powf(2.4)),
    }
}

/// Extended Reinhard on max(R, G, B), keeping hue: `peak` (relative) maps to 1 (D-63).
#[must_use]
pub fn tone_map(rgb: [f32; 3], peak: f32) -> [f32; 3] {
    let m = rgb[0].max(rgb[1]).max(rgb[2]);
    if m <= 0.0 {
        return rgb;
    }
    let mapped = m * (1.0 + m / (peak * peak)) / (1.0 + m);
    rgb.map(|c| c * mapped / m)
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol * b.abs().max(1.0)
    }

    #[test]
    fn r_15_pq_reference_points() {
        // ST 2084 / BT.2100: 0 -> 0, 1 -> 10000, ~0.5081 -> 100, ~0.7518 -> 1000, ~0.5806 -> 203.
        assert_eq!(pq_eotf(0.0), 0.0);
        assert!(close(pq_eotf(1.0), 10000.0, 1e-4));
        assert!(close(pq_eotf(0.508_078), 100.0, 1e-3), "{}", pq_eotf(0.508_078));
        assert!(close(pq_eotf(0.751_827), 1000.0, 1e-3), "{}", pq_eotf(0.751_827));
        assert!(close(pq_eotf(0.580_689), 203.0, 1e-3), "{}", pq_eotf(0.580_689));
        // Out-of-range codes (superwhite from YUV) saturate instead of producing NaN.
        assert_eq!(pq_eotf(1.5), pq_eotf(1.0));
    }

    #[test]
    fn r_15_hlg_reference_points() {
        assert_eq!(hlg_inverse_oetf(0.0), 0.0);
        assert!(close(hlg_inverse_oetf(0.5), 1.0 / 12.0, 1e-5));
        assert!(close(hlg_inverse_oetf(1.0), 1.0, 1e-4));
        // BT.2408: HLG 75 % is reference white, 203 cd/m² on a 1000 cd/m² display.
        let w = luminance_weights(Primaries::Bt2020);
        let white = linearize(Transfer::Hlg, [0.75; 3], w);
        assert!(close(white[0], 1.0, 0.01), "{white:?}");
    }

    #[test]
    fn r_15_srgb_round_trip_and_bt1886() {
        for v in [0.0, 0.01, 0.2, 0.5, 0.99, 1.0] {
            assert!(close(srgb_oetf(srgb_eotf(v)), v, 1e-5));
        }
        assert!(close(linearize(Transfer::Bt709, [0.5; 3], [0.0; 3])[0], 0.5f32.powf(2.4), 1e-6));
    }

    #[test]
    fn r_15_primaries_matrices() {
        // BT.709 luminance weights are the familiar 0.2126 / 0.7152 / 0.0722.
        let w = luminance_weights(Primaries::Bt709);
        assert!(close(w[0], 0.2126, 1e-3) && close(w[1], 0.7152, 1e-3) && close(w[2], 0.0722, 1e-3), "{w:?}");
        let w = luminance_weights(Primaries::Bt2020);
        assert!(close(w[0], 0.2627, 1e-3) && close(w[2], 0.0593, 1e-3), "{w:?}");
        // Published BT.709 -> BT.2020 matrix (BT.2087).
        let m = convert_primaries(Primaries::Bt709, Primaries::Bt2020).0;
        let expected = [[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]];
        for r in 0..3 {
            for c in 0..3 {
                assert!((m[r][c] - expected[r][c]).abs() < 1e-3, "{m:?}");
            }
        }
        // White stays white.
        let white = convert_primaries(Primaries::Bt2020, Primaries::Bt709).apply([1.0; 3]);
        assert!(white.iter().all(|&v| close(v, 1.0, 1e-4)), "{white:?}");
    }

    #[test]
    fn r_15_tone_map_keeps_hue_and_maps_peak_to_white() {
        assert_eq!(tone_map([0.0; 3], 4.0), [0.0; 3]);
        let out = tone_map([4.0, 2.0, 1.0], 4.0);
        assert!(close(out[0], 1.0, 1e-5) && close(out[1], 0.5, 1e-5) && close(out[2], 0.25, 1e-5), "{out:?}");
        // Dark values stay close to linear.
        assert!(tone_map([0.05; 3], 4.93)[0] > 0.047);
    }
}
