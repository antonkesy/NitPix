//! What a decoder reports about how a frame was coded (R-49): quantizers per block and motion
//! vectors. Filled from FFmpeg's exported side data by `nitpix-media`; FFmpeg types stay there.

/// The quantizer scale a codec uses, which sets the range of the values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QpScale {
    /// H.264 QP, 0 to 51 (more for high bit depths).
    H264,
    /// VP9 and AV1 quantizer index, 0 to 255.
    QIndex,
    /// MPEG-2 quantiser scale, 1 to 112.
    Mpeg2,
}

impl QpScale {
    /// The usual range, for color scales.
    #[must_use]
    pub const fn range(self) -> (i32, i32) {
        match self {
            Self::H264 => (0, 51),
            Self::QIndex => (0, 255),
            Self::Mpeg2 => (1, 112),
        }
    }

    /// Name of the quantizer for this scale, for labels.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "QP",
            Self::QIndex => "q index",
            Self::Mpeg2 => "quantiser scale",
        }
    }
}

/// One block's quantizer, in luma pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QpBlock {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub w: u32,
    /// Height.
    pub h: u32,
    /// The block's quantizer.
    pub qp: i32,
}

/// The luma quantizers of a frame: per block, or only the frame's when `blocks` is empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QpMap {
    /// The codec's quantizer scale.
    pub scale: QpScale,
    /// The frame's quantizer.
    pub frame_qp: i32,
    /// Per-block quantizers; empty when the decoder exported only the frame's.
    pub blocks: Vec<QpBlock>,
}

impl QpMap {
    /// The mean over the frame's area (the frame quantizer when there are no blocks).
    #[must_use]
    pub fn mean(&self) -> f64 {
        let area: u64 = self.blocks.iter().map(|b| u64::from(b.w) * u64::from(b.h)).sum();
        if area == 0 {
            return f64::from(self.frame_qp);
        }
        let sum: f64 = self.blocks.iter().map(|b| f64::from(b.qp) * f64::from(b.w) * f64::from(b.h)).sum();
        sum / area as f64
    }
}

/// A block's motion: its content moved from `src` (in the reference frame) to `dst` (in this
/// frame). Both are block centres in luma pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionVector {
    /// Which reference: negative for one before this frame in display order, positive after.
    pub direction: i8,
    /// Block width in luma pixels.
    pub w: u8,
    /// Block height in luma pixels.
    pub h: u8,
    /// Block centre in the reference frame.
    pub src: [f32; 2],
    /// Block centre in this frame.
    pub dst: [f32; 2],
}

/// Codec data of one frame; each part is `None` when the decoder didn't export it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodecData {
    /// Quantizers, when exported.
    pub qp: Option<QpMap>,
    /// Motion vectors, when exported.
    pub motion: Option<Vec<MotionVector>>,
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;

    #[test]
    fn r_49_qp_mean_weights_by_area() {
        let block = |x, w, qp| QpBlock { x, y: 0, w, h: 16, qp };
        let map = QpMap { scale: QpScale::H264, frame_qp: 30, blocks: vec![block(0, 16, 20), block(16, 48, 40)] };
        assert_eq!(map.mean(), 35.0);
        assert_eq!(QpMap { blocks: Vec::new(), ..map }.mean(), 30.0);
    }
}
