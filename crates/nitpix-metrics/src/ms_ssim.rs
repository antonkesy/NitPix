//! MS-SSIM as libvmaf's `float_ms_ssim` computes it (D-23).
//!
//! This is Wang's 5-scale MS-SSIM on the luma component, from libvmaf's IQA code (11×11 Gaussian
//! window, valid region only; 9×9 low-pass with symmetric borders before each 2× decimation).
//!
//! The arithmetic mirrors the C code's mix of `float` and `double`, so results match to about
//! 1e-6, well inside N-05's ±0.001.

use crate::{Component, MetricError, check_pair};

/// Number of scales.
pub const SCALES: usize = 5;
const ALPHAS: [f32; SCALES] = [0.0, 0.0, 0.0, 0.0, 0.1333];
const BETAS: [f32; SCALES] = [0.0448, 0.2856, 0.3001, 0.2363, 0.1333];
const GAMMAS: [f32; SCALES] = BETAS;

const GAUSSIAN: [f32; 11] =
    [0.001028, 0.007599, 0.036001, 0.109361, 0.213006, 0.266012, 0.213006, 0.109361, 0.036001, 0.007599, 0.001028];

const LPF: [[f32; 9]; 9] = [
    [0.000714, -0.000450, -0.002090, 0.007132, 0.016114, 0.007132, -0.002090, -0.000450, 0.000714],
    [-0.000450, 0.000283, 0.001316, -0.004490, -0.010146, -0.004490, 0.001316, 0.000283, -0.000450],
    [-0.002090, 0.001316, 0.006115, -0.020867, -0.047149, -0.020867, 0.006115, 0.001316, -0.002090],
    [0.007132, -0.004490, -0.020867, 0.071207, 0.160885, 0.071207, -0.020867, -0.004490, 0.007132],
    [0.016114, -0.010146, -0.047149, 0.160885, 0.363505, 0.160885, -0.047149, -0.010146, 0.016114],
    [0.007132, -0.004490, -0.020867, 0.071207, 0.160885, 0.071207, -0.020867, -0.004490, 0.007132],
    [-0.002090, 0.001316, 0.006115, -0.020867, -0.047149, -0.020867, 0.006115, 0.001316, -0.002090],
    [-0.000450, 0.000283, 0.001316, -0.004490, -0.010146, -0.004490, 0.001316, 0.000283, -0.000450],
    [0.000714, -0.000450, -0.002090, 0.007132, 0.016114, 0.007132, -0.002090, -0.000450, 0.000714],
];

/// Smallest size every scale can still fit the 11×11 window into.
pub const MIN_SIZE: u32 = 11 << (SCALES - 1);

/// A float image, rows of `w` samples.
#[derive(Clone)]
struct Image {
    w: usize,
    h: usize,
    px: Vec<f32>,
}

#[expect(clippy::cast_possible_truncation, reason = "the f64 sums narrow to f32 as in libvmaf's C code")]
impl Image {
    /// Luma in libvmaf's float range: high bit depths are divided down to 8-bit scale.
    fn from_component(c: &Component) -> Self {
        let scale = scale_divisor(c.max);
        let px = c.samples.iter().map(|&v| f32::from(v) / scale).collect();
        Self { w: c.width as usize, h: c.height as usize, px }
    }

    /// The sample at `(px - 4, py - 4)`, with borders as IQA's `KBND_SYMMETRIC`.
    fn symmetric(&self, px: usize, py: usize) -> f32 {
        self.px[mirror(py, self.h) * self.w + mirror(px, self.w)]
    }

    /// `_iqa_decimate` by 2 with the 9×9 low-pass filter.
    fn decimate(&self) -> Self {
        let (sw, sh) = (self.w / 2 + (self.w & 1), self.h / 2 + (self.h & 1));
        let mut px = Vec::with_capacity(sw * sh);
        for y in 0..sh {
            for x in 0..sw {
                // The window's top-left is (2x - 4, 2y - 4); `symmetric` takes coordinates + 4.
                let (cx, cy) = (2 * x, 2 * y);
                let mut sum = 0.0f64;
                for (v, row) in LPF.iter().enumerate() {
                    for (u, k) in row.iter().enumerate() {
                        sum += f64::from(self.symmetric(cx + u, cy + v) * k);
                    }
                }
                px.push(sum as f32);
            }
        }
        Self { w: sw, h: sh, px }
    }

    /// `_iqa_convolve` with the separable Gaussian: only where the window fits ("valid").
    fn convolve(&self) -> Self {
        let n = GAUSSIAN.len();
        let (dw, dh) = (self.w - n + 1, self.h - n + 1);
        // Horizontal pass over every row, then vertical.
        let mut horizontal = vec![0.0f32; dw * self.h];
        for y in 0..self.h {
            for x in 0..dw {
                let mut sum = 0.0f64;
                for (u, k) in GAUSSIAN.iter().enumerate() {
                    sum += f64::from(self.px[y * self.w + x + u] * k);
                }
                horizontal[y * dw + x] = sum as f32;
            }
        }
        let mut px = vec![0.0f32; dw * dh];
        for y in 0..dh {
            for x in 0..dw {
                let mut sum = 0.0f64;
                for (v, k) in GAUSSIAN.iter().enumerate() {
                    sum += f64::from(horizontal[(y + v) * dw + x] * k);
                }
                px[y * dw + x] = sum as f32;
            }
        }
        Self { w: dw, h: dh, px }
    }

    fn map(&self, other: &Self, f: impl Fn(f32, f32) -> f32) -> Self {
        Self { w: self.w, h: self.h, px: self.px.iter().zip(&other.px).map(|(&a, &b)| f(a, b)).collect() }
    }
}

/// Index `p - 4` on an axis of length `n`, mirrored at the borders repeating the edge sample
/// (IQA's `KBND_SYMMETRIC`).
const fn mirror(p: usize, n: usize) -> usize {
    if p < 4 {
        3 - p
    } else if p - 4 >= n {
        2 * n + 3 - p
    } else {
        p - 4
    }
}

/// Mean luminance, contrast and structure terms of one scale (`_iqa_ssim`, default arguments).
#[expect(clippy::cast_possible_truncation, reason = "the f64 sums narrow to f32 as in libvmaf's C code")]
fn lcs(r: &Image, d: &Image) -> [f32; 3] {
    let (k1, k2, l) = (0.01f32, 0.03f32, 255.0f32);
    let (c1, c2) = ((k1 * l) * (k1 * l), (k2 * l) * (k2 * l));
    let c3 = c2 / 2.0;
    let (mu_r, mu_d) = (r.convolve(), d.convolve());
    let rr = r.map(r, |a, b| a * b).convolve();
    let dd = d.map(d, |a, b| a * b).convolve();
    let rd = r.map(d, |a, b| a * b).convolve();
    let (mut l_sum, mut c_sum, mut s_sum) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..mu_r.px.len() {
        let (m1, m2) = (mu_r.px[i], mu_d.px[i]);
        let s1 = (rr.px[i] - m1 * m1).max(0.0);
        let s2 = (dd.px[i] - m2 * m2).max(0.0);
        let s12 = rd.px[i] - m1 * m2;
        let sigma = f64::from(s1 * s2).sqrt() as f32;
        let lum = (2.0 * f64::from(m1) * f64::from(m2) + f64::from(c1)) / f64::from(m1 * m1 + m2 * m2 + c1);
        let con = (2.0 * f64::from(sigma) + f64::from(c2)) / f64::from(s1 + s2 + c2);
        // libvmaf's fix for flat, identical regions: a tiny negative covariance counts as 0.
        let s12 = if s12 < 0.0 && sigma <= 0.0 { 0.0 } else { s12 };
        let st = (s12 + c3) / (sigma + c3);
        l_sum += lum;
        c_sum += con;
        s_sum += f64::from(st);
    }
    let n = mu_r.px.len() as f64;
    [(l_sum / n) as f32, (c_sum / n) as f32, (s_sum / n) as f32]
}

/// MS-SSIM of the luma components. `reference` and `distorted` are full component lists; YUV
/// and gray only (libvmaf has no RGB input).
///
/// # Errors
///
/// As [`check`].
pub fn ms_ssim(reference: &[Component], distorted: &[Component]) -> Result<f64, MetricError> {
    check(reference, distorted)?;
    let (r, d) = (&reference[0], &distorted[0]);
    let (mut r, mut d) = (Image::from_component(r), Image::from_component(d));
    let mut scales = [[0.0; 3]; SCALES];
    for (i, scale) in scales.iter_mut().enumerate() {
        if i > 0 {
            (r, d) = (r.decimate(), d.decimate());
        }
        *scale = lcs(&r, &d);
    }
    Ok(combine(&scales))
}

/// Checks that MS-SSIM can run on these components: luma, large enough for every scale.
///
/// # Errors
///
/// As [`check_pair`], plus [`MetricError::Unsupported`] for RGB and [`MetricError::TooSmall`]
/// below [`MIN_SIZE`].
pub fn check(reference: &[Component], distorted: &[Component]) -> Result<(), MetricError> {
    check_pair(reference, distorted)?;
    let r = &reference[0];
    if r.name != "Y" {
        return Err(MetricError::Unsupported(r.format));
    }
    if r.width.min(r.height) < MIN_SIZE {
        return Err(MetricError::TooSmall(MIN_SIZE, MIN_SIZE));
    }
    Ok(())
}

/// libvmaf's divisor that brings a bit depth's code values to 8-bit scale.
#[must_use]
pub const fn scale_divisor(max: u32) -> f32 {
    match max {
        1023 => 4.0,
        4095 => 16.0,
        65535 => 256.0,
        _ => 1.0,
    }
}

/// The MS-SSIM score from each scale's mean luminance, contrast and structure terms.
#[must_use]
pub fn combine(scales: &[[f32; 3]; SCALES]) -> f64 {
    scales.iter().enumerate().fold(1.0, |score, (i, [l, c, s])| {
        score
            * f64::from(*l).powf(f64::from(ALPHAS[i]))
            * f64::from(*c).powf(f64::from(BETAS[i]))
            * f64::from(*s).powf(f64::from(GAMMAS[i]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(w: u32, h: u32, f: impl Fn(u32, u32) -> u16) -> Vec<Component> {
        let samples = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
        vec![Component { name: "Y", width: w, height: h, max: 255, samples, format: nitpix_core::PixelFormat::Gray8 }]
    }

    #[test]
    fn r_18_identical_images_score_one() {
        let a = comp(200, 180, |x, y| ((x * 3 + y * 5) % 251) as u16);
        assert!((ms_ssim(&a, &a).unwrap() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn r_18_too_small_is_refused() {
        let a = comp(175, 200, |_, _| 0);
        assert_eq!(ms_ssim(&a, &a).unwrap_err(), MetricError::TooSmall(176, 176));
    }
}
