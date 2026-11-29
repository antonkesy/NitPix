//! Color differences per pixel, averaged over the frame (R-51, D-92). CPU references for the GPU
//! kernel in `nitpix-gpu`.
//!
//! - **CIEDE2000** for SDR: what is shown, as linear BT.709 (colors outside clamped, as FLIP's
//!   input, D-78) converted to CIELAB with the D65 white of the display. Formula and test data:
//!   Sharma, Wu and Dalal, "The CIEDE2000 color-difference formula", 2005.
//! - **ΔE ITP** for HDR (ITU-R BT.2124): linear BT.2020 light in cd/m², through ICtCp (BT.2100).
//!   One unit is about one just-noticeable difference.
//!
//! Inputs are NitPix's working values: linear BT.2020 relative to reference white (D-06), which is
//! 100 cd/m² for SDR and 203 cd/m² for HDR.

use nitpix_core::colorimetry::{Mat3, convert_primaries, rgb_to_xyz};
use nitpix_core::{Primaries, colorimetry};

/// D65 white in XYZ, Y = 1.
const D65: [f64; 3] = [0.950_455_9, 1.0, 1.089_058];

/// Linear BT.709 (0..1, white = 1) to CIELAB (D65).
#[must_use]
pub fn lab_of_linear_709(rgb: [f32; 3]) -> [f64; 3] {
    let xyz = rgb_to_xyz(Primaries::Bt709).apply(rgb);
    let f = |t: f64| {
        let d = 6.0 / 29.0;
        if t > d * d * d { t.cbrt() } else { t / (3.0 * d * d) + 4.0 / 29.0 }
    };
    let [fx, fy, fz] = [0, 1, 2].map(|i| f(f64::from(xyz[i]) / D65[i]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 between two CIELAB colors (`k_L` = `k_C` = `k_H` = 1).
#[must_use]
pub fn ciede2000(lab1: [f64; 3], lab2: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let [l1, a1, b1] = lab1;
    let [l2, a2, b2] = lab2;
    let c_mean = f64::midpoint(a1.hypot(b1), a2.hypot(b2));
    let c7 = c_mean.powi(7);
    let g = 0.5 * (1.0 - (c7 / (c7 + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            let h = b.atan2(a).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));

    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dh_big = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();

    let l_mean = f64::midpoint(l1, l2);
    let cp_mean = f64::midpoint(c1p, c2p);
    let hp_mean = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        f64::midpoint(h1p, h2p)
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hp_mean - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hp_mean).to_radians().cos()
        + 0.32 * (3.0 * hp_mean + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hp_mean - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((hp_mean - 275.0) / 25.0).powi(2)).exp();
    let cp7 = cp_mean.powi(7);
    let r_c = 2.0 * (cp7 / (cp7 + 25f64.powi(7))).sqrt();
    let l50 = (l_mean - 50.0).powi(2);
    let s_l = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let s_c = 1.0 + 0.045 * cp_mean;
    let s_h = 1.0 + 0.015 * cp_mean * t;
    let r_t = -(2.0 * d_theta * PI / 180.0).sin() * r_c;
    let (tl, tc, th) = (dl / s_l, dc / s_c, dh_big / s_h);
    (tl * tl + tc * tc + th * th + r_t * tc * th).sqrt()
}

/// ICtCp (BT.2100, PQ) of linear BT.2020 light in cd/m².
#[must_use]
pub fn ictcp(rgb_nits: [f32; 3]) -> [f64; 3] {
    let lms = [[1688.0, 2146.0, 262.0], [683.0, 2951.0, 462.0], [99.0, 309.0, 3688.0]]
        .map(|row: [f64; 3]| row.iter().zip(rgb_nits).map(|(m, c)| m / 4096.0 * f64::from(c)).sum::<f64>());
    let [l, m, s] = lms.map(|v| pq_inverse_eotf(v / 10_000.0));
    [
        0.5 * l + 0.5 * m,
        (6610.0 * l - 13613.0 * m + 7003.0 * s) / 4096.0,
        (17933.0 * l - 17390.0 * m - 543.0 * s) / 4096.0,
    ]
}

/// SMPTE ST 2084 inverse EOTF: luminance / 10000 cd/m² to the PQ signal.
fn pq_inverse_eotf(y: f64) -> f64 {
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (3424.0 / 4096.0, 2413.0 / 4096.0 * 32.0, 2392.0 / 4096.0 * 32.0);
    let p = y.max(0.0).powf(m1);
    ((c1 + c2 * p) / (1.0 + c3 * p)).powf(m2)
}

/// ΔE ITP (BT.2124) between two ICtCp colors.
#[must_use]
pub fn delta_e_itp(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (di, dt, dp) = (a[0] - b[0], 0.5 * (a[1] - b[1]), a[2] - b[2]);
    720.0 * (di * di + dt * dt + dp * dp).sqrt()
}

/// Which difference a frame pair is measured with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeltaEKind {
    /// CIEDE2000 of the SDR display values.
    Ciede2000,
    /// ΔE ITP of HDR light.
    Itp,
}

/// Working BT.2020 to linear BT.709, the display path's conversion (D-78).
#[must_use]
pub fn working_to_709() -> Mat3 {
    convert_primaries(Primaries::Bt2020, Primaries::Bt709)
}

/// The mean difference over two frames' working values (linear BT.2020, relative), as the GPU
/// kernel computes it.
///
/// # Panics
///
/// If the two slices differ in length.
#[must_use]
pub fn mean_delta_e(reference: &[[f32; 3]], test: &[[f32; 3]], kind: DeltaEKind) -> f64 {
    assert_eq!(reference.len(), test.len(), "the frames differ in size");
    let to_709 = working_to_709();
    let one = |a: [f32; 3], b: [f32; 3]| match kind {
        DeltaEKind::Ciede2000 => {
            let lab = |v: [f32; 3]| lab_of_linear_709(to_709.apply(v).map(|c| c.clamp(0.0, 1.0)));
            ciede2000(lab(a), lab(b))
        }
        DeltaEKind::Itp => {
            let nits = |v: [f32; 3]| v.map(|c| c.max(0.0) * colorimetry::HDR_WHITE_NITS);
            delta_e_itp(ictcp(nits(a)), ictcp(nits(b)))
        }
    };
    let sum: f64 = reference.iter().zip(test).map(|(a, b)| one(*a, *b)).sum();
    sum / reference.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    /// Sharma, Wu and Dalal (2005), table 1: L*a*b* pairs and their CIEDE2000.
    #[rustfmt::skip]
    const SHARMA: [([f64; 3], [f64; 3], f64); 34] = [
        ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
        ([50.0, 3.1571, -77.2803], [50.0, 0.0, -82.7485], 2.8615),
        ([50.0, 2.8361, -74.0200], [50.0, 0.0, -82.7485], 3.4412),
        ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0000),
        ([50.0, -1.1848, -84.8006], [50.0, 0.0, -82.7485], 1.0000),
        ([50.0, -0.9009, -85.5211], [50.0, 0.0, -82.7485], 1.0000),
        ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
        ([50.0, -1.0, 2.0], [50.0, 0.0, 0.0], 2.3669),
        ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0009], 7.1792),
        ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0010], 7.1792),
        ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0011], 7.2195),
        ([50.0, 2.4900, -0.0010], [50.0, -2.4900, 0.0012], 7.2195),
        ([50.0, -0.0010, 2.4900], [50.0, 0.0009, -2.4900], 4.8045),
        ([50.0, -0.0010, 2.4900], [50.0, 0.0010, -2.4900], 4.8045),
        ([50.0, -0.0010, 2.4900], [50.0, 0.0011, -2.4900], 4.7461),
        ([50.0, 2.5000, 0.0], [50.0, 0.0, -2.5000], 4.3065),
        ([50.0, 2.5000, 0.0], [73.0, 25.0, -18.0], 27.1492),
        ([50.0, 2.5000, 0.0], [61.0, -5.0, 29.0], 22.8977),
        ([50.0, 2.5000, 0.0], [56.0, -27.0, -3.0], 31.9030),
        ([50.0, 2.5000, 0.0], [58.0, 24.0, 15.0], 19.4535),
        ([50.0, 2.5000, 0.0], [50.0, 3.1736, 0.5854], 1.0000),
        ([50.0, 2.5000, 0.0], [50.0, 3.2972, 0.0], 1.0000),
        ([50.0, 2.5000, 0.0], [50.0, 1.8634, 0.5757], 1.0000),
        ([50.0, 2.5000, 0.0], [50.0, 3.2592, 0.3350], 1.0000),
        ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644),
        ([63.0109, -31.0961, -5.8663], [62.8187, -29.7946, -4.0864], 1.2630),
        ([61.2901, 3.7196, -5.3901], [61.4292, 2.2480, -4.9620], 1.8731),
        ([35.0831, -44.1164, 3.7933], [35.0232, -40.0716, 1.5901], 1.8645),
        ([22.7233, 20.0904, -46.6940], [23.0331, 14.9730, -42.5619], 2.0373),
        ([36.4612, 47.8580, 18.3852], [36.2715, 50.5065, 21.2231], 1.4146),
        ([90.8027, -2.0831, 1.4410], [91.1528, -1.6435, 0.0447], 1.4441),
        ([90.9257, -0.5406, -0.9208], [88.6381, -0.8985, -0.7239], 1.5381),
        ([6.7747, -0.2908, -2.4247], [5.8714, -0.0985, -2.2286], 0.6377),
        ([2.0776, 0.0795, -1.1350], [0.9033, -0.0636, -0.5514], 0.9082),
    ];

    #[test]
    fn r_51_ciede2000_matches_sharmas_test_data() {
        for (i, (a, b, expected)) in SHARMA.iter().enumerate() {
            let d = ciede2000(*a, *b);
            assert!((d - expected).abs() < 5e-5, "pair {}: {d:.4} vs {expected}", i + 1);
            // Symmetric.
            assert!((ciede2000(*b, *a) - d).abs() < 1e-9, "pair {}", i + 1);
        }
    }

    #[test]
    fn r_51_lab_of_white_and_black() {
        let white = lab_of_linear_709([1.0; 3]);
        assert!((white[0] - 100.0).abs() < 1e-3 && white[1].abs() < 1e-2 && white[2].abs() < 1e-2, "{white:?}");
        assert_eq!(lab_of_linear_709([0.0; 3]), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn r_51_ictcp_of_greys_and_itp_scale() {
        // Greys have no chroma; 10000 cd/m² is I = 1.
        let [i, ct, cp] = ictcp([10_000.0; 3]);
        assert!((i - 1.0).abs() < 1e-9 && ct.abs() < 1e-12 && cp.abs() < 1e-12);
        let (a, b) = (ictcp([100.0; 3]), ictcp([101.0; 3]));
        assert!(((delta_e_itp(a, b)) - 720.0 * (b[0] - a[0])).abs() < 1e-9);
        // About 1 JND for a 1 % step at 100 cd/m².
        assert!((0.5..2.0).contains(&delta_e_itp(a, b)), "{}", delta_e_itp(a, b));
    }
}
