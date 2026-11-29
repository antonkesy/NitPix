//! CPU reference for the scope kernels (rule 9).

use super::{BINS, ChannelStats, Region, Scopes};

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..BINS, as the shader does")]
fn bin(v: f32) -> usize {
    ((v.max(0.0) * 256.0) as usize).min(BINS - 1)
}

/// Cb, Cr in 0..1 (see `chroma` in `scopes.wgsl`).
fn chroma(c: [f32; 3], yuv: bool) -> [f32; 2] {
    if yuv {
        return [c[1], c[2]];
    }
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    [(c[2] - y) / 1.8556 + 0.5, (c[0] - y) / 1.5748 + 0.5]
}

/// Scopes of code values (`[f32; 4]` per pixel, row by row, `width` wide) within `region`.
#[must_use]
pub fn compute(codes: &[[f32; 4]], width: u32, region: Region, yuv: bool) -> Scopes {
    let mut histogram: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; BINS]);
    let mut waveform: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; BINS * BINS]);
    let mut vectorscope = vec![0u32; BINS * BINS];
    let (mut sum, mut sq, mut min, mut max) = ([0.0f64; 3], [0.0f64; 3], [f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let span = (region.x1 - region.x0) as usize;
    for y in region.y0..region.y1 {
        for x in region.x0..region.x1 {
            let c = codes[(y * width + x) as usize];
            let column = (((x - region.x0) as usize) * BINS / span).min(BINS - 1);
            for ch in 0..3 {
                let b = bin(c[ch]);
                histogram[ch][b] += 1;
                waveform[ch][b * BINS + column] += 1;
                let v = f64::from(c[ch]);
                sum[ch] += v;
                sq[ch] += v * v;
                min[ch] = min[ch].min(v);
                max[ch] = max[ch].max(v);
            }
            let [cb, cr] = chroma([c[0], c[1], c[2]], yuv);
            vectorscope[bin(cr) * BINS + bin(cb)] += 1;
        }
    }
    let n = region.pixels() as f64;
    let stats = std::array::from_fn(|ch| finish(sum[ch], sq[ch], min[ch], max[ch], n));
    Scopes { histogram, waveform, vectorscope, stats, pixels: region.pixels() }
}

#[expect(clippy::suspicious_operation_groupings, reason = "variance as E[x²] − E[x]²")]
fn finish(sum: f64, sq: f64, min: f64, max: f64, n: f64) -> ChannelStats {
    if n == 0.0 {
        return ChannelStats::default();
    }
    let mean = sum / n;
    ChannelStats { mean, min, max, std_dev: (sq / n - mean * mean).max(0.0).sqrt() }
}

/// Statistics from the stats kernel's partials: per workgroup, the sum, the sum of squares, the
/// min and the max as four `vec4`s.
#[must_use]
pub fn combine_partials(partials: &[[f32; 16]], pixels: u64) -> [ChannelStats; 3] {
    let (mut sum, mut sq, mut min, mut max) = ([0.0f64; 3], [0.0f64; 3], [f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in partials {
        for ch in 0..3 {
            sum[ch] += f64::from(p[ch]);
            sq[ch] += f64::from(p[4 + ch]);
            min[ch] = min[ch].min(f64::from(p[8 + ch]));
            max[ch] = max[ch].max(f64::from(p[12 + ch]));
        }
    }
    std::array::from_fn(|ch| finish(sum[ch], sq[ch], min[ch], max[ch], pixels as f64))
}

/// The error histogram (see `scopes_error.wgsl`).
#[must_use]
pub fn error_histogram(a: &[[f32; 4]], b: &[[f32; 4]], width: u32, region: Region, max_code: f32) -> Vec<u32> {
    let mut bins = vec![0u32; BINS];
    let scale = max_code / BINS as f32;
    for y in region.y0..region.y1 {
        for x in region.x0..region.x1 {
            let i = (y * width + x) as usize;
            let d: [f32; 3] = std::array::from_fn(|c| (a[i][c] - b[i][c]).abs());
            bins[bin(d[0].max(d[1]).max(d[2]) * scale)] += 1;
        }
    }
    bins
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    #[test]
    fn r_42_r_45_known_frame() {
        // 4×1: Y 0, 0.5, 0.5, 1 with neutral chroma.
        let codes = [[0.0, 0.5, 0.5, 1.0], [0.5, 0.5, 0.5, 1.0], [0.5, 0.5, 0.5, 1.0], [1.0, 0.5, 0.5, 1.0]];
        let s = compute(&codes, 4, Region::full(4, 1), true);
        assert_eq!((s.histogram[0][0], s.histogram[0][128], s.histogram[0][255]), (1, 2, 1));
        assert_eq!(s.vectorscope[128 * BINS + 128], 4);
        // Waveform: column 64 (second pixel) has level 128.
        assert_eq!(s.waveform[0][128 * BINS + 64], 1);
        assert_eq!(s.stats[0].mean, 0.5);
        assert_eq!((s.stats[0].min, s.stats[0].max), (0.0, 1.0));
        assert!((s.stats[0].std_dev - 0.125f64.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn r_42_error_histogram_counts_code_steps() {
        let a = [[10.0 / 1023.0, 0.5, 0.5, 1.0]; 2];
        let b = [[12.0 / 1023.0, 0.5, 0.5, 1.0], [10.0 / 1023.0, 0.5, 0.5, 1.0]];
        let bins = error_histogram(&a, &b, 2, Region::full(2, 1), 1023.0);
        assert_eq!((bins[0], bins[2]), (1, 1));
    }
}
