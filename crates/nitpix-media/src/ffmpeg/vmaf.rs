//! VMAF through FFmpeg's `libvmaf` filter (R-19, D-16).
//!
//! The filter only reports per-frame scores in its log, which it writes when the graph closes. So
//! a [`Vmaf`] run takes frame pairs in order (VMAF's motion feature needs the previous frame) and
//! reads the scores from a temporary JSON log at the end.

use std::ffi::CString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use nitpix_core::{Frame, PixelFormat};
use rsmpeg::avfilter::{AVFilter, AVFilterGraph};
use rsmpeg::avutil::AVFrame;
use rsmpeg::error::RsmpegError;

use crate::Error;

/// Whether the loaded FFmpeg has the `libvmaf` filter. Without it VMAF is hidden (R-19).
pub fn available() -> bool {
    AVFilter::get_by_name(c"libvmaf").is_some()
}

/// Per-frame VMAF scores (default model, `vmaf_v0.6.1`) and their mean.
#[derive(Clone, Debug, PartialEq)]
pub struct VmafScores {
    pub frames: Vec<f64>,
    pub mean: f64,
}

/// One VMAF run over a sequence of (distorted, reference) frame pairs.
pub struct Vmaf {
    /// Freed explicitly: dropping it makes libvmaf write its log.
    graph: Option<AVFilterGraph>,
    log: PathBuf,
    format: PixelFormat,
    size: (u32, u32),
    pushed: i64,
}

impl Vmaf {
    /// Sets up a run for frames of this size and format. Planar YUV at 8, 10 or 12 bit, plus
    /// NV12 and P010 (handed to the filter as their planar equivalents).
    pub fn new(width: u32, height: u32, format: PixelFormat, threads: u32) -> Result<Self, Error> {
        if !available() {
            return Err(Error::Vmaf("the loaded FFmpeg has no libvmaf filter".into()));
        }
        let planar = planar_format(format).ok_or_else(|| Error::UnsupportedPixelFormat(format.to_string()))?;
        static RUN: AtomicU64 = AtomicU64::new(0);
        let log = std::env::temp_dir().join(format!(
            "nitpix-vmaf-{}-{}.json",
            std::process::id(),
            RUN.fetch_add(1, Ordering::Relaxed)
        ));
        fn err(what: &'static str) -> impl Fn(RsmpegError) -> Error {
            move |e| Error::Vmaf(format!("{what}: {e}"))
        }

        let graph = AVFilterGraph::new();
        {
            let buffer = AVFilter::get_by_name(c"buffer").expect("FFmpeg always has buffer");
            let args = CString::new(format!(
                "video_size={width}x{height}:pix_fmt={}:time_base=1/25:pixel_aspect=1/1",
                super::convert::av_pixel_format(planar)
            ))
            .expect("no NUL");
            let mut dist = graph.create_filter_context(&buffer, c"dist", Some(&args)).map_err(err("buffer"))?;
            let mut reference = graph.create_filter_context(&buffer, c"ref", Some(&args)).map_err(err("buffer"))?;
            // Options are set one by one: in an option string, the colon of a Windows path
            // (C:\...) would end the value.
            let log_path = CString::new(log.display().to_string())
                .map_err(|_| Error::Vmaf("temporary path contains NUL".into()))?;
            let libvmaf = AVFilter::get_by_name(c"libvmaf").expect("checked above");
            let mut vmaf = graph
                .alloc_filter_context(&libvmaf, c"vmaf")
                .ok_or_else(|| Error::Vmaf("allocating libvmaf".into()))?;
            vmaf.opt_set(c"log_fmt", c"json").map_err(err("libvmaf log_fmt"))?;
            vmaf.opt_set(c"log_path", &log_path).map_err(err("libvmaf log_path"))?;
            vmaf.opt_set_int(c"n_threads", i64::from(threads)).map_err(err("libvmaf n_threads"))?;
            vmaf.init_str(None).map_err(err("libvmaf"))?;
            let sink = AVFilter::get_by_name(c"buffersink").expect("FFmpeg always has buffersink");
            let mut out = graph.create_filter_context(&sink, c"out", None).map_err(err("buffersink"))?;
            dist.link(0, &mut vmaf, 0).map_err(err("link"))?;
            reference.link(0, &mut vmaf, 1).map_err(err("link"))?;
            vmaf.link(0, &mut out, 0).map_err(err("link"))?;
            graph.config().map_err(err("configuring the graph"))?;
        }
        Ok(Self { graph: Some(graph), log, format, size: (width, height), pushed: 0 })
    }

    /// Adds the next frame pair.
    pub fn push(&mut self, distorted: &Frame, reference: &Frame) -> Result<(), Error> {
        for frame in [distorted, reference] {
            if frame.format != self.format || (frame.width, frame.height) != self.size {
                return Err(Error::Vmaf(format!(
                    "expected {}×{} {}, got {}×{} {}",
                    self.size.0, self.size.1, self.format, frame.width, frame.height, frame.format
                )));
            }
        }
        for (name, frame) in [(c"dist", distorted), (c"ref", reference)] {
            let av = planar_av_frame(frame, self.pushed)?;
            let mut src = self.graph().get_filter(name).expect("created in new");
            src.buffersrc_add_frame(Some(av), None).map_err(|e| Error::Vmaf(format!("adding a frame: {e}")))?;
        }
        self.pushed += 1;
        self.drain()
    }

    /// Ends the run and returns the scores.
    pub fn finish(mut self) -> Result<VmafScores, Error> {
        for name in [c"dist", c"ref"] {
            let mut src = self.graph().get_filter(name).expect("created in new");
            src.buffersrc_add_frame(None, None).map_err(|e| Error::Vmaf(format!("ending the input: {e}")))?;
        }
        self.drain()?;
        // Freeing the graph uninitializes the filter, which writes the log.
        self.graph = None;
        let text =
            std::fs::read_to_string(&self.log).map_err(|e| Error::Vmaf(format!("reading the libvmaf log: {e}")))?;
        parse_log(&text)
    }

    fn drain(&mut self) -> Result<(), Error> {
        let mut out = self.graph().get_filter(c"out").expect("created in new");
        loop {
            match out.buffersink_get_frame(None) {
                Ok(_) => {}
                Err(RsmpegError::BufferSinkDrainError | RsmpegError::BufferSinkEofError) => return Ok(()),
                Err(e) => return Err(Error::Vmaf(format!("reading the filter output: {e}"))),
            }
        }
    }
}

impl Vmaf {
    fn graph(&self) -> &AVFilterGraph {
        self.graph.as_ref().expect("only freed by finish, which consumes self")
    }
}

impl Drop for Vmaf {
    fn drop(&mut self) {
        // Free the graph first: that writes the log, which is then removed.
        self.graph = None;
        let _ = std::fs::remove_file(&self.log);
    }
}

/// The planar layout libvmaf takes for each supported format.
fn planar_format(format: PixelFormat) -> Option<PixelFormat> {
    use PixelFormat as P;
    match format {
        P::Nv12 => Some(P::Yuv420P8),
        P::P010 => Some(P::Yuv420P10),
        P::Yuv420P8 | P::Yuv422P8 | P::Yuv444P8 | P::Yuv420P10 | P::Yuv422P10 | P::Yuv444P10 => Some(format),
        P::Yuv420P12 | P::Yuv422P12 | P::Yuv444P12 => Some(format),
        _ => None,
    }
}

/// Copies a CPU frame into a planar AVFrame. NV12/P010 chroma is de-interleaved (and P010 shifted
/// down to 10 bit); sample values are not changed.
fn planar_av_frame(frame: &Frame, pts: i64) -> Result<AVFrame, Error> {
    let planar = planar_format(frame.format).ok_or_else(|| Error::UnsupportedPixelFormat(frame.format.to_string()))?;
    let planes = frame.cpu_planes().ok_or_else(|| Error::Vmaf("the frame has no CPU pixels".into()))?;
    let mut av = AVFrame::new();
    av.set_format(super::convert::av_pixel_format(planar));
    av.set_width(frame.width as i32);
    av.set_height(frame.height as i32);
    av.set_pts(pts);
    av.alloc_buffer().map_err(|e| Error::Vmaf(format!("allocating a frame: {e}")))?;
    let bytes = planar.sample_bytes();
    for p in 0..3 {
        let (w, h) = planar.plane_size(p, frame.width, frame.height).expect("three planes");
        let row_bytes = w as usize * bytes;
        let linesize = av.linesize[p] as usize;
        let dst_base = av.data_mut()[p];
        for y in 0..h as usize {
            let mut row = vec![0u8; row_bytes];
            match frame.format {
                PixelFormat::Nv12 | PixelFormat::P010 => {
                    let src = planes[p.min(1)].row(y).expect("validated plane");
                    let shift = if frame.format == PixelFormat::P010 { 6 } else { 0 };
                    for x in 0..w as usize {
                        // Interleaved UV: component 0 is U, 1 is V.
                        let i = if p == 0 { x } else { 2 * x + (p - 1) };
                        if bytes == 2 {
                            let v = u16::from_le_bytes([src[2 * i], src[2 * i + 1]]) >> shift;
                            row[2 * x..2 * x + 2].copy_from_slice(&v.to_le_bytes());
                        } else {
                            row[x] = src[i];
                        }
                    }
                }
                _ => row.copy_from_slice(&planes[p].row(y).expect("validated plane")[..row_bytes]),
            }
            // SAFETY: alloc_buffer gave plane p at least `h` rows of `linesize >= row_bytes` bytes.
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr(), dst_base.add(y * linesize), row_bytes) };
        }
    }
    Ok(av)
}

/// Reads the per-frame `vmaf` values from libvmaf's JSON log.
fn parse_log(text: &str) -> Result<VmafScores, Error> {
    let bad = |what: &str| Error::Vmaf(format!("unexpected libvmaf log: {what}"));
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
    Ok(VmafScores { frames, mean })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_19_log_parsing() {
        let log = r#"{"frames": [{"frameNum": 0, "metrics": {"vmaf": 90.5}}, {"frameNum": 1, "metrics": {"vmaf": 80.5}}],
                      "pooled_metrics": {"vmaf": {"mean": 85.5}}}"#;
        assert_eq!(parse_log(log).unwrap(), VmafScores { frames: vec![90.5, 80.5], mean: 85.5 });
    }

    #[test]
    fn r_19_rgb_is_refused() {
        assert!(planar_format(PixelFormat::Rgb8).is_none());
        assert_eq!(planar_format(PixelFormat::P010), Some(PixelFormat::Yuv420P10));
    }
}
