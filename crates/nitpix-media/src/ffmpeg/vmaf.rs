//! VMAF through FFmpeg's `libvmaf` filter (R-19, D-16).
//!
//! The filter only reports per-frame scores in its log, which it writes when the graph closes. So
//! a [`Vmaf`] run takes frame pairs in order (VMAF's motion feature needs the previous frame) and
//! reads the scores from a temporary JSON log at the end.

use std::ffi::CString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use nitpix_core::{Frame, PixelFormat};
use rsmpeg::avfilter::AVFilter;

use super::pair::PairGraph;
use crate::Error;

/// Whether the loaded FFmpeg has the `libvmaf` filter. Without it VMAF is hidden (R-19).
#[must_use]
pub fn available() -> bool {
    AVFilter::get_by_name(c"libvmaf").is_some()
}

/// The VMAF models built into libvmaf (R-51).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VmafModel {
    /// `vmaf_v0.6.1`: 1080p TV viewing.
    #[default]
    V061,
    /// `vmaf_v0.6.1neg`: "no enhancement gain", not rewarding sharpening and contrast boosts.
    V061Neg,
    /// `vmaf_4k_v0.6.1`: 4K TV viewing.
    FourK,
}

impl VmafModel {
    /// Every model, in menu order.
    pub const ALL: [Self; 3] = [Self::V061, Self::V061Neg, Self::FourK];

    /// libvmaf's name of the built-in model.
    #[must_use]
    pub const fn version(self) -> &'static str {
        match self {
            Self::V061 => "vmaf_v0.6.1",
            Self::V061Neg => "vmaf_v0.6.1neg",
            Self::FourK => "vmaf_4k_v0.6.1",
        }
    }

    /// Name for the UI.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::V061 => "VMAF (v0.6.1)",
            Self::V061Neg => "VMAF NEG",
            Self::FourK => "VMAF 4K",
        }
    }
}

/// What a run computes besides VMAF.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VmafOptions {
    /// The model.
    pub model: VmafModel,
    /// CAMBI, libvmaf's banding score of the distorted frames (0 = none, higher = more banding).
    pub cambi: bool,
}

/// Per-frame scores and their means.
#[derive(Clone, Debug, PartialEq)]
pub struct VmafScores {
    /// VMAF per frame.
    pub frames: Vec<f64>,
    /// Mean VMAF.
    pub mean: f64,
    /// Per-frame CAMBI, when asked for.
    pub cambi: Option<Vec<f64>>,
}

/// One VMAF run over a sequence of (distorted, reference) frame pairs.
#[derive(Debug)]
pub struct Vmaf {
    graph: PairGraph,
    log: PathBuf,
}

impl Vmaf {
    /// Sets up a run for frames of this size and format. Planar YUV at 8, 10 or 12 bit, plus
    /// NV12 and P010 (handed to the filter as their planar equivalents).
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the loaded FFmpeg has no libvmaf or the filter can't be set up,
    /// [`Error::UnsupportedPixelFormat`] for other formats.
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        threads: u32,
        options: VmafOptions,
    ) -> Result<Self, Error> {
        static RUN: AtomicU64 = AtomicU64::new(0);

        if !available() {
            return Err(Error::Filter { filter: "VMAF", message: "the loaded FFmpeg has no libvmaf filter".into() });
        }
        let log = std::env::temp_dir().join(format!(
            "nitpix-vmaf-{}-{}.json",
            std::process::id(),
            RUN.fetch_add(1, Ordering::Relaxed)
        ));
        let c_string = |s: String| {
            CString::new(s).map_err(|e| Error::Filter { filter: "VMAF", message: format!("option value: {e}") })
        };
        let log_path = c_string(log.display().to_string())?;
        let model = c_string(format!("version={}", options.model.version()))?;
        let graph = PairGraph::new(c"libvmaf", "VMAF", width, height, format, |vmaf| {
            vmaf.opt_set(c"log_fmt", c"json")?;
            vmaf.opt_set(c"log_path", &log_path)?;
            vmaf.opt_set(c"model", &model)?;
            if options.cambi {
                vmaf.opt_set(c"feature", c"name=cambi")?;
            }
            vmaf.opt_set_int(c"n_threads", i64::from(threads))
        })?;
        Ok(Self { graph, log })
    }

    /// Adds the next frame pair.
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the frames don't match the run or the filter fails.
    pub fn push(&mut self, distorted: &Frame, reference: &Frame) -> Result<(), Error> {
        self.graph.push(distorted, reference).map(drop)
    }

    /// Ends the run and returns the scores.
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the filter fails or its log can't be read.
    pub fn finish(mut self) -> Result<VmafScores, Error> {
        self.graph.finish()?;
        // Freeing the graph uninitializes the filter, which writes the log.
        self.graph.close();
        let text = std::fs::read_to_string(&self.log)
            .map_err(|e| Error::Filter { filter: "VMAF", message: format!("reading the libvmaf log: {e}") })?;
        parse_log(&text)
    }
}

impl Drop for Vmaf {
    fn drop(&mut self) {
        // Free the graph first: that writes the log, which is then removed.
        self.graph.close();
        // A log that was never written is fine.
        drop(std::fs::remove_file(&self.log));
    }
}

/// Reads the per-frame `vmaf` (and `cambi`) values from libvmaf's JSON log.
fn parse_log(text: &str) -> Result<VmafScores, Error> {
    let bad = |what: &str| Error::Filter { filter: "VMAF", message: format!("unexpected libvmaf log: {what}") };
    let json: serde_json::Value = serde_json::from_str(text).map_err(|e| bad(&e.to_string()))?;
    let frames = json["frames"]
        .as_array()
        .ok_or_else(|| bad("no frames"))?
        .iter()
        .map(|f| f["metrics"]["vmaf"].as_f64().ok_or_else(|| bad("a frame without vmaf")))
        .collect::<Result<Vec<f64>, Error>>()?;
    let mean = json["pooled_metrics"]["vmaf"]["mean"]
        .as_f64()
        .unwrap_or_else(|| if frames.is_empty() { f64::NAN } else { frames.iter().sum::<f64>() / frames.len() as f64 });
    let frame_list = json["frames"].as_array().ok_or_else(|| bad("no frames"))?;
    let cambi: Option<Vec<f64>> = frame_list.iter().map(|f| f["metrics"]["cambi"].as_f64()).collect();
    Ok(VmafScores { frames, mean, cambi: cambi.filter(|c| !c.is_empty()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_19_log_parsing() {
        let log = r#"{"frames": [{"frameNum": 0, "metrics": {"vmaf": 90.5}}, {"frameNum": 1, "metrics": {"vmaf": 80.5}}],
                      "pooled_metrics": {"vmaf": {"mean": 85.5}}}"#;
        assert_eq!(parse_log(log).unwrap(), VmafScores { frames: vec![90.5, 80.5], mean: 85.5, cambi: None });
        let log = r#"{"frames": [{"frameNum": 0, "metrics": {"vmaf": 90.5, "cambi": 1.25}}]}"#;
        assert_eq!(parse_log(log).unwrap().cambi, Some(vec![1.25]));
    }
}
