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
    pub const ALL: [VmafModel; 3] = [VmafModel::V061, VmafModel::V061Neg, VmafModel::FourK];

    /// libvmaf's name of the built-in model.
    pub fn version(self) -> &'static str {
        match self {
            VmafModel::V061 => "vmaf_v0.6.1",
            VmafModel::V061Neg => "vmaf_v0.6.1neg",
            VmafModel::FourK => "vmaf_4k_v0.6.1",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VmafModel::V061 => "VMAF (v0.6.1)",
            VmafModel::V061Neg => "VMAF NEG",
            VmafModel::FourK => "VMAF 4K",
        }
    }
}

/// What a run computes besides VMAF.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VmafOptions {
    pub model: VmafModel,
    /// CAMBI, libvmaf's banding score of the distorted frames (0 = none, higher = more banding).
    pub cambi: bool,
}

/// Per-frame scores and their means.
#[derive(Clone, Debug, PartialEq)]
pub struct VmafScores {
    pub frames: Vec<f64>,
    pub mean: f64,
    /// Per-frame CAMBI, when asked for.
    pub cambi: Option<Vec<f64>>,
}

/// One VMAF run over a sequence of (distorted, reference) frame pairs.
pub struct Vmaf {
    graph: PairGraph,
    log: PathBuf,
}

impl Vmaf {
    /// Sets up a run for frames of this size and format. Planar YUV at 8, 10 or 12 bit, plus
    /// NV12 and P010 (handed to the filter as their planar equivalents).
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        threads: u32,
        options: VmafOptions,
    ) -> Result<Self, Error> {
        if !available() {
            return Err(Error::Filter { filter: "VMAF", message: "the loaded FFmpeg has no libvmaf filter".into() });
        }
        static RUN: AtomicU64 = AtomicU64::new(0);
        let log = std::env::temp_dir().join(format!(
            "nitpix-vmaf-{}-{}.json",
            std::process::id(),
            RUN.fetch_add(1, Ordering::Relaxed)
        ));
        let log_path = CString::new(log.display().to_string())
            .map_err(|_| Error::Filter { filter: "VMAF", message: "temporary path contains NUL".into() })?;
        let model = CString::new(format!("version={}", options.model.version())).expect("no NUL");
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
    pub fn push(&mut self, distorted: &Frame, reference: &Frame) -> Result<(), Error> {
        self.graph.push(distorted, reference).map(drop)
    }

    /// Ends the run and returns the scores.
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
        let _ = std::fs::remove_file(&self.log);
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
