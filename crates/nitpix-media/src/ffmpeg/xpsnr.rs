//! XPSNR through FFmpeg's `xpsnr` filter (R-51, D-91).
//!
//! The extended perceptually weighted PSNR (Helmrich et al., Fraunhofer HHI), per frame and plane.
//! The filter is temporal, so pairs go in in display order; it tags each output frame with
//! `lavfi.xpsnr.xpsnr.{y,u,v}`.

use nitpix_core::{Frame, PixelFormat};
use rsmpeg::avfilter::AVFilter;
use rsmpeg::avutil::AVFrame;

use super::pair::{PairGraph, metadata_number};
use crate::Error;

/// Whether the loaded FFmpeg has the `xpsnr` filter.
#[must_use]
pub fn available() -> bool {
    AVFilter::get_by_name(c"xpsnr").is_some()
}

/// One frame's XPSNR in dB per plane (Y, U, V); +∞ for identical planes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XpsnrFrame {
    /// Y, U and V in dB.
    pub planes: [f64; 3],
}

/// One XPSNR run over (distorted, reference) frame pairs.
#[derive(Debug)]
pub struct Xpsnr {
    graph: PairGraph,
    frames: Vec<XpsnrFrame>,
}

impl Xpsnr {
    /// Sets up a run for frames of this size and format (as [`crate::ffmpeg::vmaf::Vmaf::new`]).
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the loaded FFmpeg has no `xpsnr` filter or it can't be set up,
    /// [`Error::UnsupportedPixelFormat`] for other formats.
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Result<Self, Error> {
        let graph = PairGraph::new(c"xpsnr", "XPSNR", width, height, format, |_| Ok(()))?;
        Ok(Self { graph, frames: Vec::new() })
    }

    /// Adds the next pair; returns the frames finished so far (the filter may lag a frame).
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the frames don't match the run or the filter fails.
    pub fn push(&mut self, distorted: &Frame, reference: &Frame) -> Result<&[XpsnrFrame], Error> {
        let out = self.graph.push(distorted, reference)?;
        self.take(&out)?;
        Ok(&self.frames)
    }

    /// Ends the run and returns every frame's values.
    ///
    /// # Errors
    ///
    /// [`Error::Filter`] when the filter fails.
    pub fn finish(mut self) -> Result<Vec<XpsnrFrame>, Error> {
        let out = self.graph.finish()?;
        self.take(&out)?;
        self.graph.close();
        Ok(std::mem::take(&mut self.frames))
    }

    fn take(&mut self, out: &[AVFrame]) -> Result<(), Error> {
        for frame in out {
            let plane = |key| {
                metadata_number(frame, key).ok_or_else(|| Error::Filter {
                    filter: "XPSNR",
                    message: "an output frame without lavfi.xpsnr metadata".into(),
                })
            };
            self.frames.push(XpsnrFrame {
                planes: [
                    plane(c"lavfi.xpsnr.xpsnr.y")?,
                    plane(c"lavfi.xpsnr.xpsnr.u")?,
                    plane(c"lavfi.xpsnr.xpsnr.v")?,
                ],
            });
        }
        Ok(())
    }
}
