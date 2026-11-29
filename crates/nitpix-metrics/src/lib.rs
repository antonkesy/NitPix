//! Quality metrics between a reference and a distorted frame (R-18), computed as the reference
//! tools in N-05 compute them (D-04, D-22 to D-25).
//!
//! The functions here are the CPU references: exact, simple and used to check the GPU kernels.
//! Every metric works on [`Component`]s, the frame's color components at native bit depth, so
//! frames in different storage layouts of the same samples (NV12 and planar 4:2:0, P010 and
//! 10-bit planar) compare directly.

#![forbid(unsafe_code)]

pub mod component;
pub mod delta_e;
pub mod flip;
pub mod ms_ssim;
pub mod psnr;
pub mod ssim;

pub use component::{Component, components};
pub use ms_ssim::ms_ssim;
pub use psnr::Psnr;
pub use ssim::Ssim;

use nitpix_core::PixelFormat;

/// Why a metric couldn't be computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MetricError {
    /// R-41: metrics need equal resolution.
    #[error("{0}×{1} vs. {2}×{3}")]
    Size(u32, u32, u32, u32),
    /// The frames' components differ in count, size or bit depth.
    #[error("different sample layouts: {0} vs. {1}")]
    Layout(PixelFormat, PixelFormat),
    /// The metric doesn't take this format.
    #[error("{0} is not supported by this metric")]
    Unsupported(PixelFormat),
    /// The frames are smaller than the metric's window.
    #[error("too small for this metric (needs at least {0}×{1})")]
    TooSmall(u32, u32),
    /// The frame lives on the GPU or a hardware surface.
    #[error("the frame has no CPU pixels")]
    NoCpuPlanes,
}

/// Checks that two component lists can be compared: same count, sizes and bit depths.
///
/// # Errors
///
/// [`MetricError::Size`] or [`MetricError::Layout`] when they differ.
pub fn check_pair(reference: &[Component], distorted: &[Component]) -> Result<(), MetricError> {
    let (r, d) = (&reference[0], &distorted[0]);
    if (r.width, r.height) != (d.width, d.height) {
        return Err(MetricError::Size(r.width, r.height, d.width, d.height));
    }
    let same = reference.len() == distorted.len()
        && reference
            .iter()
            .zip(distorted)
            .all(|(a, b)| (a.width, a.height, a.max, a.name) == (b.width, b.height, b.max, b.name));
    if same { Ok(()) } else { Err(MetricError::Layout(r.format, d.format)) }
}

/// The share of all samples that each component holds; FFmpeg weights its "average" and "All"
/// values this way.
#[must_use]
pub fn weights(components: &[Component]) -> Vec<f64> {
    let size = |c: &Component| f64::from(c.width) * f64::from(c.height);
    let total: f64 = components.iter().map(size).sum();
    components.iter().map(|c| size(c) / total).collect()
}
