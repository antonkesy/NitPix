//! FLIP (R-18, D-23): a port of the CPU path of NVIDIA's reference implementation.
//!
//! The source is `FLIP.h` (<https://github.com/NVlabs/flip>, BSD-3-Clause, commit d3ab02a). LDR-FLIP compares two
//! linear RGB images in [0, 1]; HDR-FLIP tone maps both (ACES) at a range of exposures and keeps
//! the largest LDR-FLIP error per pixel.
//!
//! The arithmetic is `f32` in the same order as the C++ code.

use std::f32::consts::PI;

/// A linear RGB image (BT.709 / sRGB primaries), row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbImage {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `width × height` pixels, row by row.
    pub px: Vec<[f32; 3]>,
}

/// Pixels per degree of visual angle for a viewer `dist` meters from a monitor `width_m`
/// meters wide showing `resolution_x` pixels.
#[must_use]
pub fn ppd(dist: f32, resolution_x: f32, width_m: f32) -> f32 {
    dist * (resolution_x / width_m) * (PI / 180.0)
}

/// FLIP's default: 0.7 m from a 0.7 m wide 4K monitor (≈ 67 PPD).
#[must_use]
pub fn default_ppd() -> f32 {
    ppd(0.7, 3840.0, 0.7)
}

// Constants of the FLIP paper.
/// Share of the color error range below `pccmax` (`gpc`) and what it maps to (`gpt`).
pub const GPC: f32 = 0.4;
/// See [`GPC`].
pub const GPT: f32 = 0.95;
const GQC: f32 = 0.7;
const GW: f32 = 0.082;
const GQF: f32 = 0.5;

const ILLUMINANT: [f32; 3] = [0.950_428_55, 1.0, 1.088_900_4];
const INV_ILLUMINANT: [f32; 3] = [1.052_156_9, 1.0, 0.918_357_7];

/// ACES tone mapping coefficients, with FLIP's 0.6 pre-exposure cancellation.
const ACES: [f32; 6] = [0.6 * 0.6 * 2.51, 0.6 * 0.03, 0.0, 0.6 * 0.6 * 2.43, 0.6 * 0.59, 0.14];

fn mul(v: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    [v[0] * s[0], v[1] * s[1], v[2] * s[2]]
}

fn linear_rgb_to_xyz(c: [f32; 3]) -> [f32; 3] {
    let a = [
        [10_135_552.0 / 24_577_794.0, 8_788_810.0 / 24_577_794.0, 4_435_075.0 / 24_577_794.0],
        [2_613_072.0 / 12_288_897.0, 8_788_810.0 / 12_288_897.0, 887_015.0 / 12_288_897.0],
        [1_425_312.0 / 73_733_384.0, 8_788_810.0 / 73_733_384.0, 70_074_184.0 / 73_733_384.0],
    ];
    a.map(|r: [f32; 3]| r[0] * c[0] + r[1] * c[1] + r[2] * c[2])
}

fn xyz_to_linear_rgb(c: [f32; 3]) -> [f32; 3] {
    let a: [[f32; 3]; 3] = [
        [3.241_003_3, -1.537_398_9, -0.498_615_87],
        [-0.969_224_3, 1.875_930_1, 0.041_554_224],
        [0.055_639_423, -0.204_011_2, 1.057_148_9],
    ];
    a.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2])
}

fn xyz_to_lab(c: [f32; 3]) -> [f32; 3] {
    let delta = 6.0f32 / 29.0;
    let delta_cube = delta * (delta * delta);
    let factor = 1.0 / (3.0 * (delta * delta));
    let term = 4.0f32 / 29.0;
    let f = |v: f32| if v > delta_cube { v.cbrt() } else { factor * v + term };
    let x = mul(c, INV_ILLUMINANT).map(f);
    [116.0 * x[1] - 16.0, 500.0 * (x[0] - x[1]), 200.0 * (x[1] - x[2])]
}

fn xyz_to_ycxcz(c: [f32; 3]) -> [f32; 3] {
    let x = mul(c, INV_ILLUMINANT);
    [116.0 * x[1] - 16.0, 500.0 * (x[0] - x[1]), 200.0 * (x[1] - x[2])]
}

fn ycxcz_to_xyz(c: [f32; 3]) -> [f32; 3] {
    let y = (c[0] + 16.0) / 116.0;
    let (cx, cz) = (c[1] / 500.0, c[2] / 200.0);
    mul([y + cx, y, y - cz], ILLUMINANT)
}

fn hunt(luminance: f32, chrominance: f32) -> f32 {
    0.01 * luminance * chrominance
}

fn hyab(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).abs() + (a[1] - b[1]).hypot(a[2] - b[2])
}

/// The largest color difference FLIP expects (green vs. blue), after the `gqc` power.
#[must_use]
pub fn max_distance() -> f32 {
    let hunted = |lab: [f32; 3]| [lab[0], hunt(lab[0], lab[1]), hunt(lab[0], lab[2])];
    let green = hunted(xyz_to_lab(linear_rgb_to_xyz([0.0, 1.0, 0.0])));
    let blue = hunted(xyz_to_lab(linear_rgb_to_xyz([0.0, 0.0, 1.0])));
    hyab(green, blue).powf(GQC)
}

/// `a·√(π/b)·exp(−π²x²/b)`.
fn gaussian_ab(x2: f32, a: f32, b: f32) -> f32 {
    a * (PI / b).sqrt() * (-(PI * PI) * x2 / b).exp()
}

/// The square root of the above, to separate a sum of Gaussians.
fn gaussian_sqrt(x2: f32, a: f32, b: f32) -> f32 {
    (a * (PI / b).sqrt()).sqrt() * (-(PI * PI) * x2 / b).exp()
}

/// The CSF filters: (Y, Cx) and the two separated Cz Gaussians, per tap.
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "the radius is a few dozen pixels at any real PPD")]
pub fn spatial_filters(ppd: f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let (a1, b1) = ([1.0f32, 1.0, 34.1], [0.0047f32, 0.0053, 0.04]);
    let (a2, b2) = ([0.0f32, 0.0, 13.5], [1.0e-5f32, 1.0e-5, 0.025]);
    let max_b = b1[0].max(b1[1]).max(b1[2].max(b2[0])).max(b2[1].max(b2[2]));
    let radius = (3.0 * (max_b / (2.0 * PI * PI)).sqrt() * ppd).ceil() as i32;
    let dx = 1.0 / ppd;
    let (mut ycx, mut cz) = (Vec::new(), Vec::new());
    let (mut sum_ycx, mut sum_cz) = ([0.0f32; 2], [0.0f32; 2]);
    for x in -radius..=radius {
        let ix = x as f32 * dx;
        let ix2 = ix * ix;
        let v = [gaussian_ab(ix2, a1[0], b1[0]), gaussian_ab(ix2, a1[1], b1[1])];
        let w = [gaussian_sqrt(ix2, a1[2], b1[2]), gaussian_sqrt(ix2, a2[2], b2[2])];
        for c in 0..2 {
            sum_ycx[c] += v[c];
            sum_cz[c] += w[c];
        }
        ycx.push(v);
        cz.push(w);
    }
    let norm_cz = 1.0 / sum_cz[0].hypot(sum_cz[1]);
    let ycx = ycx.iter().map(|v| [v[0] * (1.0 / sum_ycx[0]), v[1] * (1.0 / sum_ycx[1])]).collect();
    let cz = cz.iter().map(|w| [w[0] * norm_cz, w[1] * norm_cz]).collect();
    (ycx, cz)
}

/// Gaussian, its first and its second derivative, normalized as FLIP does.
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "the radius is a few dozen pixels at any real PPD")]
pub fn feature_filter(ppd: f32) -> Vec<[f32; 3]> {
    let sd = 0.5 * GW * ppd;
    let radius = (3.0 * sd).ceil() as i32;
    let gaussian = |x: f32| (-(x * x) / (2.0 * sd * sd)).exp();
    let (mut g_sum, mut dg_neg, mut dg_pos, mut ddg_neg, mut ddg_pos) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut taps = Vec::new();
    for x in -radius..=radius {
        let xf = x as f32;
        let g = gaussian(xf);
        g_sum += g;
        let dg = -xf * g;
        if dg > 0.0 {
            dg_pos += dg;
        } else {
            dg_neg -= dg;
        }
        let ddg = (xf * xf / (sd * sd) - 1.0) * g;
        if ddg > 0.0 {
            ddg_pos += ddg;
        } else {
            ddg_neg -= ddg;
        }
        taps.push([g, dg, ddg]);
    }
    taps.iter()
        .map(|t| {
            [
                t[0] / g_sum,
                t[1] / if t[1] > 0.0 { dg_pos } else { dg_neg },
                t[2] / if t[2] > 0.0 { ddg_pos } else { ddg_neg },
            ]
        })
        .collect()
}

/// LDR-FLIP error map of two linear RGB images (clamped to [0, 1]).
#[must_use]
pub fn ldr(reference: &RgbImage, test: &RgbImage, ppd: f32) -> Vec<f32> {
    let to_ycxcz = |img: &RgbImage| -> Vec<[f32; 3]> {
        img.px.iter().map(|&c| xyz_to_ycxcz(linear_rgb_to_xyz(c.map(|v| v.clamp(0.0, 1.0))))).collect()
    };
    let (r, t) = (to_ycxcz(reference), to_ycxcz(test));
    let (w, h) = (reference.width, reference.height);
    let mut error = color_difference(&r, &t, w, h, ppd);
    feature_difference(&r, &t, w, h, ppd, &mut error);
    error
}

/// Index of tap `k` of a filter `2 * half + 1` taps wide centred on `i`, clamped to `0..n`.
fn tap_index(i: usize, k: usize, half: usize, n: usize) -> usize {
    (i + k).saturating_sub(half).min(n - 1)
}

fn color_difference(r: &[[f32; 3]], t: &[[f32; 3]], w: usize, h: usize, ppd: f32) -> Vec<f32> {
    let cmax = max_distance();
    let pccmax = GPC * cmax;
    let (ycx, cz) = spatial_filters(ppd);
    let half = ycx.len() / 2;
    // Horizontal pass: (Y, Cx) and the two Cz components, for both images.
    let mut inter = vec![[[0.0f32; 4]; 2]; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [[0.0f32; 4]; 2];
            for (k, (&wy, &wz)) in ycx.iter().zip(&cz).enumerate() {
                let xx = tap_index(x, k, half, w);
                for (k, img) in [r, t].into_iter().enumerate() {
                    let c = img[y * w + xx];
                    acc[k][0] += wy[0] * c[0];
                    acc[k][1] += wy[1] * c[1];
                    acc[k][2] += wz[0] * c[2];
                    acc[k][3] += wz[1] * c[2];
                }
            }
            inter[y * w + x] = acc;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [[0.0f32; 4]; 2];
            for (k, (&wy, &wz)) in ycx.iter().zip(&cz).enumerate() {
                let yy = tap_index(y, k, half, h);
                for (k, a) in acc.iter_mut().enumerate() {
                    let v = inter[yy * w + x][k];
                    a[0] += wy[0] * v[0];
                    a[1] += wy[1] * v[1];
                    a[2] += wz[0] * v[2];
                    a[3] += wz[1] * v[3];
                }
            }
            let lab = acc.map(|a| {
                let rgb = xyz_to_linear_rgb(ycxcz_to_xyz([a[0], a[1], a[2] + a[3]])).map(|v| v.clamp(0.0, 1.0));
                let lab = xyz_to_lab(linear_rgb_to_xyz(rgb));
                [lab[0], hunt(lab[0], lab[1]), hunt(lab[0], lab[2])]
            });
            let mut d = hyab(lab[0], lab[1]).powf(GQC);
            d = if d < pccmax { d * (GPT / pccmax) } else { GPT + ((d - pccmax) / (cmax - pccmax)) * (1.0 - GPT) };
            out[y * w + x] = d;
        }
    }
    out
}

fn feature_difference(r: &[[f32; 3]], t: &[[f32; 3]], w: usize, h: usize, ppd: f32, error: &mut [f32]) {
    let filter = feature_filter(ppd);
    let half = filter.len() / 2;
    let (one_over_116, sixteen_over_116) = (1.0f32 / 116.0, 16.0f32 / 116.0);
    let mut inter = vec![[[0.0f32; 3]; 2]; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [[0.0f32; 3]; 2];
            for (k, &f) in filter.iter().enumerate() {
                let xx = tap_index(x, k, half, w);
                for (k, img) in [r, t].into_iter().enumerate() {
                    let v = img[y * w + xx][0] * one_over_116 + sixteen_over_116;
                    acc[k][0] += f[1] * v;
                    acc[k][1] += f[2] * v;
                    acc[k][2] += f[0] * v;
                }
            }
            inter[y * w + x] = acc;
        }
    }
    let norm = 1.0 / 2.0f32.sqrt();
    for y in 0..h {
        for x in 0..w {
            // Per image: dx, ddx, dy, ddy.
            let mut acc = [[0.0f32; 4]; 2];
            for (k, &f) in filter.iter().enumerate() {
                let yy = tap_index(y, k, half, h);
                for (k, a) in acc.iter_mut().enumerate() {
                    let v = inter[yy * w + x][k];
                    a[0] += f[0] * v[0];
                    a[1] += f[0] * v[1];
                    a[2] += f[1] * v[2];
                    a[3] += f[2] * v[2];
                }
            }
            let edge = |a: [f32; 4]| a[0].hypot(a[2]);
            let point = |a: [f32; 4]| a[1].hypot(a[3]);
            let edge_diff = (edge(acc[0]) - edge(acc[1])).abs();
            let point_diff = (point(acc[0]) - point(acc[1])).abs();
            let feature = (norm * edge_diff.max(point_diff)).powf(GQF);
            let i = y * w + x;
            error[i] = error[i].powf(1.0 - feature);
        }
    }
}

/// The exposure range HDR-FLIP covers, from the reference image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exposures {
    /// The lowest exposure, in stops.
    pub start: f32,
    /// The highest exposure, in stops.
    pub stop: f32,
    /// Number of exposures from `start` to `stop`, at least 2.
    pub count: usize,
}

impl Exposures {
    /// As FLIP computes them for ACES: from the brightest pixel to the median luminance.
    #[must_use]
    pub fn of(reference: &RgbImage) -> Self {
        Self::from_luminance(reference.px.iter().map(|p| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).collect())
    }

    /// The same from the reference's luminance values.
    #[must_use]
    #[expect(clippy::suspicious_operation_groupings, reason = "the root of FLIP's ACES quadratic, as written")]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "at least 2, and a float image spans far fewer stops than usize holds"
    )]
    pub fn from_luminance(mut luminance: Vec<f32>) -> Self {
        let t = 0.85f32;
        let (a, b, c) = (ACES[0] - t * ACES[3], ACES[1] - t * ACES[4], ACES[2] - t * ACES[5]);
        let x_max = if a == 0.0 {
            -c / b
        } else {
            let d1 = -0.5 * (b / a);
            d1 + ((d1 * d1) - (c / a)).sqrt()
        };
        let y_max = luminance.iter().copied().fold(-1e30f32, f32::max);
        let mid = luminance.len() / 2;
        let median = *luminance.select_nth_unstable_by(mid, f32::total_cmp).1;
        let median = median.max(f32::EPSILON);
        let (start, stop) = ((x_max / y_max).log2(), (x_max / median).log2());
        Self { start, stop, count: 2f32.max((stop - start).ceil()) as usize }
    }

    /// The `i`th of the `count` exposures, in stops.
    #[must_use]
    pub fn exposure(&self, i: usize) -> f32 {
        let step = (self.stop - self.start) / (self.count - 1) as f32;
        self.start + i as f32 * step
    }
}

/// ACES tone mapping of `c` at `exposure` stops, clamped to [0, 1].
pub(crate) fn tone_map(c: [f32; 3], exposure: f32) -> [f32; 3] {
    let m = 2f32.powf(exposure);
    c.map(|v| {
        let v = v * m;
        (((v * v) * ACES[0] + v * ACES[1] + ACES[2]) / (v * v * ACES[3] + v * ACES[4] + ACES[5])).clamp(0.0, 1.0)
    })
}

/// HDR-FLIP error map: the largest LDR-FLIP error over the exposures, per pixel.
#[must_use]
pub fn hdr(reference: &RgbImage, test: &RgbImage, ppd: f32) -> (Vec<f32>, Exposures) {
    let exposures = Exposures::of(reference);
    let mut error = vec![0.0f32; reference.px.len()];
    for i in 0..exposures.count {
        let e = exposures.exposure(i);
        let exposed = |img: &RgbImage| RgbImage { px: img.px.iter().map(|&c| tone_map(c, e)).collect(), ..img.clone() };
        for (out, v) in error.iter_mut().zip(ldr(&exposed(reference), &exposed(test), ppd)) {
            if v > *out {
                *out = v;
            }
        }
    }
    (error, exposures)
}

/// Mean of an error map, as FLIP reports it.
#[must_use]
pub fn mean(error: &[f32]) -> f64 {
    error.iter().map(|&v| f64::from(v)).sum::<f64>() / error.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> RgbImage {
        RgbImage {
            width: w,
            height: h,
            px: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect(),
        }
    }

    #[test]
    fn r_18_identical_images_have_no_error() {
        let a = image(40, 30, |x, y| [x as f32 / 40.0, y as f32 / 30.0, 0.5]);
        assert!(ldr(&a, &a, default_ppd()).iter().all(|&e| e == 0.0));
    }

    #[test]
    fn r_18_flip_grows_with_the_difference() {
        let a = image(40, 30, |x, _| [x as f32 / 40.0; 3]);
        let small = image(40, 30, |x, _| [x as f32 / 40.0 * 0.97; 3]);
        let large = image(40, 30, |x, _| [x as f32 / 40.0 * 0.5; 3]);
        let (s, l) = (mean(&ldr(&a, &small, default_ppd())), mean(&ldr(&a, &large, default_ppd())));
        assert!(0.0 < s && s < l && l <= 1.0, "{s} {l}");
    }

    #[test]
    fn default_ppd_is_about_67() {
        assert!((default_ppd() - 67.02).abs() < 0.01);
    }
}
