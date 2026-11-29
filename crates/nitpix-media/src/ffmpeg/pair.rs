//! A two-input FFmpeg filter fed with frame pairs in order (D-16, D-91): `buffer` (distorted) and
//! `buffer` (reference) into one filter, into a `buffersink`. The metric filters (libvmaf, xpsnr)
//! run on it; they are temporal, so pairs go in in display order.

use std::ffi::{CStr, CString};

use nitpix_core::{Frame, PixelFormat};
use rsmpeg::avfilter::{AVFilter, AVFilterContextMut, AVFilterGraph};
use rsmpeg::avutil::AVFrame;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use crate::Error;

pub(crate) struct PairGraph {
    /// Freed explicitly by [`PairGraph::close`]: some filters write their results then.
    graph: Option<AVFilterGraph>,
    /// The filter's name, for errors.
    name: &'static str,
    format: PixelFormat,
    size: (u32, u32),
    pushed: i64,
}

impl std::fmt::Debug for PairGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairGraph")
            .field("name", &self.name)
            .field("format", &self.format)
            .field("size", &self.size)
            .field("pushed", &self.pushed)
            .finish_non_exhaustive()
    }
}

impl PairGraph {
    /// Builds the graph for frames of this size and format. `configure` sets the filter's
    /// options; they are set one by one because, in an option string, the colon of a Windows path
    /// (`C:\...`) would end the value.
    pub(crate) fn new(
        filter: &CStr,
        name: &'static str,
        width: u32,
        height: u32,
        format: PixelFormat,
        configure: impl FnOnce(&mut AVFilterContextMut<'_>) -> Result<(), RsmpegError>,
    ) -> Result<Self, Error> {
        let planar = planar_format(format).ok_or_else(|| Error::UnsupportedPixelFormat(format.to_string()))?;
        let err =
            |what: &'static str| move |e: RsmpegError| Error::Filter { filter: name, message: format!("{what}: {e}") };
        let graph = AVFilterGraph::new();
        {
            let missing = |filter: &str| Error::Filter { filter: name, message: format!("no {filter} filter") };
            let buffer = AVFilter::get_by_name(c"buffer").ok_or_else(|| missing("buffer"))?;
            let args = CString::new(format!(
                "video_size={width}x{height}:pix_fmt={}:time_base=1/25:pixel_aspect=1/1",
                super::convert::av_pixel_format(planar)
            ))
            .map_err(|e| Error::Filter { filter: name, message: e.to_string() })?;
            let mut dist = graph.create_filter_context(&buffer, c"dist", Some(&args)).map_err(err("buffer"))?;
            let mut reference = graph.create_filter_context(&buffer, c"ref", Some(&args)).map_err(err("buffer"))?;
            let definition = AVFilter::get_by_name(filter)
                .ok_or_else(|| Error::Filter { filter: name, message: "not in the loaded FFmpeg".into() })?;
            let mut metric = graph
                .alloc_filter_context(&definition, c"metric")
                .ok_or_else(|| Error::Filter { filter: name, message: "allocating the filter".into() })?;
            configure(&mut metric).map_err(err("options"))?;
            metric.init_str(None).map_err(err("init"))?;
            let sink = AVFilter::get_by_name(c"buffersink").ok_or_else(|| missing("buffersink"))?;
            let mut out = graph.create_filter_context(&sink, c"out", None).map_err(err("buffersink"))?;
            dist.link(0, &mut metric, 0).map_err(err("link"))?;
            reference.link(0, &mut metric, 1).map_err(err("link"))?;
            metric.link(0, &mut out, 0).map_err(err("link"))?;
            graph.config().map_err(err("configuring the graph"))?;
        }
        Ok(Self { graph: Some(graph), name, format, size: (width, height), pushed: 0 })
    }

    const fn error(&self, message: String) -> Error {
        Error::Filter { filter: self.name, message }
    }

    /// Adds the next pair; returns the frames the filter put out (with their metadata).
    pub(crate) fn push(&mut self, distorted: &Frame, reference: &Frame) -> Result<Vec<AVFrame>, Error> {
        for frame in [distorted, reference] {
            if frame.format != self.format || (frame.width, frame.height) != self.size {
                return Err(self.error(format!(
                    "expected {}×{} {}, got {}×{} {}",
                    self.size.0, self.size.1, self.format, frame.width, frame.height, frame.format
                )));
            }
        }
        for (input, frame) in [(c"dist", distorted), (c"ref", reference)] {
            let av = planar_av_frame(frame, self.pushed).map_err(|e| self.error(e))?;
            let mut src = self.filter(input)?;
            src.buffersrc_add_frame(Some(av), None).map_err(|e| self.error(format!("adding a frame: {e}")))?;
        }
        self.pushed += 1;
        self.drain()
    }

    /// Ends the input and returns the remaining output frames. The graph stays open until
    /// [`PairGraph::close`].
    pub(crate) fn finish(&self) -> Result<Vec<AVFrame>, Error> {
        for input in [c"dist", c"ref"] {
            let mut src = self.filter(input)?;
            src.buffersrc_add_frame(None, None).map_err(|e| self.error(format!("ending the input: {e}")))?;
        }
        self.drain()
    }

    /// Frees the graph, which uninitializes the filter (libvmaf writes its log then).
    pub(crate) fn close(&mut self) {
        self.graph = None;
    }

    fn drain(&self) -> Result<Vec<AVFrame>, Error> {
        let mut out = self.filter(c"out")?;
        let mut frames = Vec::new();
        loop {
            match out.buffersink_get_frame(None) {
                Ok(frame) => frames.push(frame),
                Err(RsmpegError::BufferSinkDrainError | RsmpegError::BufferSinkEofError) => return Ok(frames),
                Err(e) => return Err(self.error(format!("reading the filter output: {e}"))),
            }
        }
    }

    /// One of the filters created in [`PairGraph::new`].
    fn filter(&self, name: &CStr) -> Result<AVFilterContextMut<'_>, Error> {
        let graph = self.graph.as_ref().ok_or_else(|| self.error("used after close".into()))?;
        graph.get_filter(name).ok_or_else(|| self.error(format!("no filter {}", name.to_string_lossy())))
    }
}

/// A number from an output frame's metadata, e.g. `lavfi.xpsnr.xpsnr.y`.
pub(crate) fn metadata_number(frame: &AVFrame, key: &CStr) -> Option<f64> {
    // SAFETY: the frame's metadata is NULL or a valid dictionary; av_dict_get returns NULL or an
    // entry it owns.
    let entry = unsafe { ffi::av_dict_get(frame.metadata, key.as_ptr(), std::ptr::null(), 0) };
    // SAFETY: NULL or a valid entry.
    let entry = unsafe { entry.as_ref() }?;
    // SAFETY: an entry's value is a NUL-terminated string.
    let value = unsafe { CStr::from_ptr(entry.value) };
    value.to_str().ok()?.trim().parse().ok()
}

/// The planar layout the metric filters take for each supported format.
pub(crate) const fn planar_format(format: PixelFormat) -> Option<PixelFormat> {
    use PixelFormat as P;
    match format {
        P::Nv12 => Some(P::Yuv420P8),
        P::P010 => Some(P::Yuv420P10),
        P::Yuv420P8
        | P::Yuv422P8
        | P::Yuv444P8
        | P::Yuv420P10
        | P::Yuv422P10
        | P::Yuv444P10
        | P::Yuv420P12
        | P::Yuv422P12
        | P::Yuv444P12 => Some(format),
        _ => None,
    }
}

/// Copies a CPU frame into a planar `AVFrame`. NV12/P010 chroma is de-interleaved (and P010 shifted
/// down to 10 bit); sample values are not changed.
fn planar_av_frame(frame: &Frame, pts: i64) -> Result<AVFrame, String> {
    let planar = planar_format(frame.format).ok_or_else(|| format!("unsupported format {}", frame.format))?;
    let planes = frame.cpu_planes().ok_or_else(|| "the frame has no CPU pixels".to_owned())?;
    let mut av = AVFrame::new();
    av.set_format(super::convert::av_pixel_format(planar));
    av.set_width(i32::try_from(frame.width).map_err(|e| e.to_string())?);
    av.set_height(i32::try_from(frame.height).map_err(|e| e.to_string())?);
    av.set_pts(pts);
    av.alloc_buffer().map_err(|e| format!("allocating a frame: {e}"))?;
    let bytes = planar.sample_bytes();
    let truncated = || "a plane is shorter than its frame".to_owned();
    for (p, layout) in planar.planes().iter().enumerate() {
        let (w, h) = layout.size(frame.width, frame.height);
        let row_bytes = w as usize * bytes;
        let linesize = usize::try_from(av.linesize[p]).map_err(|e| e.to_string())?;
        let dst_base = av.data_mut()[p];
        for y in 0..h as usize {
            let mut row = vec![0u8; row_bytes];
            match frame.format {
                PixelFormat::Nv12 | PixelFormat::P010 => {
                    let src = planes[p.min(1)].row(y).ok_or_else(truncated)?;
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
                _ => row.copy_from_slice(&planes[p].row(y).ok_or_else(truncated)?[..row_bytes]),
            }
            // SAFETY: alloc_buffer gave plane p at least `h` rows of `linesize >= row_bytes` bytes.
            let dst = unsafe { dst_base.add(y * linesize) };
            // SAFETY: `dst` has room for `row_bytes` (see above), and `row` is a separate buffer.
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr(), dst, row_bytes) };
        }
    }
    Ok(av)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_is_refused() {
        assert!(planar_format(PixelFormat::Rgb8).is_none());
        assert_eq!(planar_format(PixelFormat::P010), Some(PixelFormat::Yuv420P10));
    }
}
