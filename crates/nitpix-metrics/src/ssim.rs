//! SSIM as FFmpeg's `ssim` filter computes it (D-22): x264-style 8×8 windows on a 4-pixel grid,
//! built from 4×4 block sums, averaged per component; "All" weights the components by their
//! share of samples.

use crate::{Component, MetricError, check_pair, weights};

/// SSIM of one frame pair, per component.
#[derive(Clone, Debug, PartialEq)]
pub struct Ssim {
    /// One entry per component, in component order.
    pub components: Vec<ComponentSsim>,
}

/// SSIM of one component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComponentSsim {
    /// Component name (Y, U, V or R, G, B).
    pub name: &'static str,
    /// Mean SSIM over the windows.
    pub ssim: f64,
    /// Share of all samples (FFmpeg's plane weight).
    pub weight: f64,
}

impl Ssim {
    /// The SSIM of a frame pair.
    ///
    /// # Errors
    ///
    /// As [`check_pair`].
    pub fn compute(reference: &[Component], distorted: &[Component]) -> Result<Self, MetricError> {
        check_pair(reference, distorted)?;
        let components = reference
            .iter()
            .zip(distorted)
            .zip(weights(reference))
            .map(|((r, d), weight)| ComponentSsim { name: r.name, ssim: ssim_component(d, r), weight })
            .collect();
        Ok(Self { components })
    }

    /// FFmpeg's "All": the components weighted by their share of samples.
    #[must_use]
    pub fn all(&self) -> f64 {
        self.components.iter().map(|c| c.ssim * c.weight).sum()
    }

    /// `-10 · log10(1 - ssim)`.
    #[must_use]
    pub fn db(ssim: f64) -> f64 {
        -10.0 * (1.0 - ssim).log10()
    }

    /// The mean over frames of each component. `None` for no frames.
    #[must_use]
    pub fn mean(frames: &[Self]) -> Option<Self> {
        let first = frames.first()?;
        let n = frames.len() as f64;
        let components = first
            .components
            .iter()
            .enumerate()
            .map(|(i, c)| ComponentSsim { ssim: frames.iter().map(|f| f.components[i].ssim).sum::<f64>() / n, ..*c })
            .collect();
        Some(Self { components })
    }
}

/// Sums over one 4×4 block: Σa, Σb, Σ(a² + b²), Σab.
#[derive(Clone, Copy, Default)]
struct BlockSums([i64; 4]);

impl std::ops::Add for BlockSums {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + rhs.0[i]))
    }
}

fn block(a: &Component, b: &Component, bx: u32, by: u32) -> BlockSums {
    let mut s = [0i64; 4];
    for y in 4 * by..4 * by + 4 {
        for x in 4 * bx..4 * bx + 4 {
            let (p, q) = (i64::from(a.at(x, y)), i64::from(b.at(x, y)));
            s[0] += p;
            s[1] += q;
            s[2] += p * p + q * q;
            s[3] += p * q;
        }
    }
    BlockSums(s)
}

/// SSIM of one 8×8 window from its sums (FFmpeg's `ssim_end1`, 64 samples).
fn window(s: BlockSums, max: u32) -> f64 {
    let max = f64::from(max);
    let c1 = (0.01 * 0.01 * max * max * 64.0 + 0.5).floor();
    let c2 = (0.03 * 0.03 * max * max * 64.0 * 63.0 + 0.5).floor();
    let [s1, s2, ss, s12] = s.0;
    let vars = ss * 64 - s1 * s1 - s2 * s2;
    let covar = s12 * 64 - s1 * s2;
    ((2 * s1 * s2) as f64 + c1) * ((2 * covar) as f64 + c2) / (((s1 * s1 + s2 * s2) as f64 + c1) * (vars as f64 + c2))
}

/// Mean SSIM over the 8×8 windows at every 4th sample, inside the area covered by whole 4×4
/// blocks. NaN if there is no full window (component smaller than 8×8).
pub(crate) fn ssim_component(a: &Component, b: &Component) -> f64 {
    let (bw, bh) = (a.width / 4, a.height / 4);
    if bw < 2 || bh < 2 {
        return f64::NAN;
    }
    let mut total = 0.0;
    let mut above: Vec<BlockSums> = (0..bw).map(|x| block(a, b, x, 0)).collect();
    for by in 1..bh {
        let row: Vec<BlockSums> = (0..bw).map(|x| block(a, b, x, by)).collect();
        for x in 0..bw as usize - 1 {
            total += window(above[x] + above[x + 1] + row[x] + row[x + 1], a.max);
        }
        above = row;
    }
    total / (f64::from(bh - 1) * f64::from(bw - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(w: u32, h: u32, f: impl Fn(u32, u32) -> u16) -> Component {
        let samples = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
        Component { name: "Y", width: w, height: h, max: 255, samples, format: nitpix_core::PixelFormat::Gray8 }
    }

    #[test]
    fn r_18_identical_components_score_one() {
        let a = comp(32, 16, |x, y| ((x * 7 + y * 13) % 256) as u16);
        let s = Ssim::compute(std::slice::from_ref(&a), std::slice::from_ref(&a)).unwrap();
        assert!((s.all() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn r_18_noise_lowers_ssim() {
        let a = comp(32, 16, |x, y| ((x * 7 + y * 13) % 200) as u16);
        let b = comp(32, 16, |x, y| u16::try_from((x * 7 + y * 13) % 200 + (x * y) % 9).unwrap());
        let s = Ssim::compute(&[a], &[b]).unwrap().all();
        assert!(s > 0.0 && s < 1.0, "{s}");
    }
}
