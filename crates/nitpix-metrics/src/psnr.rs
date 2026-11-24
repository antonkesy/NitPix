//! PSNR as FFmpeg's `psnr` filter computes it: per component from the mean squared error at
//! native bit depth, plus an average over all samples (R-18).

use crate::{Component, MetricError, check_pair, weights};

/// Squared-error statistics of one frame pair, per component.
#[derive(Clone, Debug, PartialEq)]
pub struct Psnr {
    pub components: Vec<ComponentMse>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentMse {
    pub name: &'static str,
    pub mse: f64,
    pub max: u32,
    /// Share of all samples (FFmpeg's plane weight).
    pub weight: f64,
}

impl Psnr {
    pub fn compute(reference: &[Component], distorted: &[Component]) -> Result<Self, MetricError> {
        check_pair(reference, distorted)?;
        let weights = weights(reference);
        let components = reference
            .iter()
            .zip(distorted)
            .zip(weights)
            .map(|((r, d), weight)| {
                let sse: u64 = r
                    .samples
                    .iter()
                    .zip(&d.samples)
                    .map(|(&a, &b)| {
                        let e = u64::from(a.abs_diff(b));
                        e * e
                    })
                    .sum();
                ComponentMse { name: r.name, mse: sse as f64 / r.len() as f64, max: r.max, weight }
            })
            .collect();
        Ok(Self { components })
    }

    /// PSNR of component `i` in dB; +∞ for identical samples (D-25).
    pub fn psnr(&self, i: usize) -> f64 {
        let c = &self.components[i];
        psnr(c.mse, f64::from(c.max))
    }

    /// MSE over all samples: the components' MSE weighted by their share of samples.
    pub fn mse_avg(&self) -> f64 {
        self.components.iter().map(|c| c.mse * c.weight).sum()
    }

    /// PSNR over all samples, with the peak weighted the same way.
    pub fn psnr_avg(&self) -> f64 {
        let max: f64 = self.components.iter().map(|c| f64::from(c.max) * c.weight).sum();
        psnr(self.mse_avg(), max)
    }

    /// The average over frames: from the mean MSE, as FFmpeg computes it, not the mean of the
    /// per-frame PSNR (D-24). `None` for no frames.
    pub fn mean(frames: &[Psnr]) -> Option<Psnr> {
        let first = frames.first()?;
        let n = frames.len() as f64;
        let components = first
            .components
            .iter()
            .enumerate()
            .map(|(i, c)| ComponentMse {
                mse: frames.iter().map(|f| f.components[i].mse).sum::<f64>() / n,
                ..c.clone()
            })
            .collect();
        Some(Psnr { components })
    }
}

/// `10 · log10(max² / mse)`.
pub fn psnr(mse: f64, max: f64) -> f64 {
    if mse == 0.0 { f64::INFINITY } else { 10.0 * (max * max / mse).log10() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(name: &'static str, samples: Vec<u16>, max: u32) -> Component {
        Component {
            name,
            width: samples.len() as u32,
            height: 1,
            max,
            samples,
            format: nitpix_core::PixelFormat::Gray8,
        }
    }

    #[test]
    fn r_18_psnr_of_known_errors() {
        let r = [comp("Y", vec![10, 20, 30, 40], 255)];
        let d = [comp("Y", vec![12, 20, 30, 40], 255)];
        let p = Psnr::compute(&r, &d).unwrap();
        assert_eq!(p.components[0].mse, 1.0);
        assert!((p.psnr(0) - 48.130_803_608).abs() < 1e-6);
    }

    #[test]
    fn r_18_identical_frames_are_infinite() {
        let r = [comp("Y", vec![1, 2, 3], 1023)];
        assert_eq!(Psnr::compute(&r, &r).unwrap().psnr_avg(), f64::INFINITY);
    }

    #[test]
    fn r_18_average_over_frames_uses_mean_mse() {
        let r = [comp("Y", vec![0; 4], 255)];
        let a = Psnr::compute(&r, &[comp("Y", vec![0, 0, 0, 0], 255)]).unwrap();
        let b = Psnr::compute(&r, &[comp("Y", vec![2, 2, 2, 2], 255)]).unwrap();
        let mean = Psnr::mean(&[a, b]).unwrap();
        assert_eq!(mean.components[0].mse, 2.0);
        assert!(mean.psnr(0).is_finite());
    }

    #[test]
    fn r_41_different_sizes_are_refused() {
        let r = [comp("Y", vec![0; 4], 255)];
        let d = [comp("Y", vec![0; 3], 255)];
        assert_eq!(Psnr::compute(&r, &d).unwrap_err().to_string(), "4×1 vs. 3×1");
    }
}
