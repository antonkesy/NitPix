//! A frame's color components as separate sample arrays at native bit depth.

use nitpix_core::{Frame, PixelFormat};

use crate::MetricError;

/// One color component (Y, U, V or R, G, B) of a frame: `width × height` samples in rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Y, U, V, R, G or B.
    pub name: &'static str,
    /// Width in samples.
    pub width: u32,
    /// Height in samples.
    pub height: u32,
    /// Largest code value: `2^bit_depth - 1`.
    pub max: u32,
    /// `width × height` code values, row by row.
    pub samples: Vec<u16>,
    /// The frame's pixel format, for error messages.
    pub format: PixelFormat,
}

impl Component {
    /// Number of samples.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether there are no samples.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The sample at `(x, y)`.
    #[must_use]
    pub fn at(&self, x: u32, y: u32) -> u16 {
        self.samples[(y * self.width + x) as usize]
    }
}

/// Splits a frame into its color components. Alpha is not a color component and is left out.
/// Float formats have no integer code values and are not supported.
///
/// # Errors
///
/// [`MetricError::Unsupported`] for float formats, [`MetricError::NoCpuPlanes`] for frames
/// without CPU planes.
pub fn components(frame: &Frame) -> Result<Vec<Component>, MetricError> {
    let format = frame.format;
    if format.is_float() {
        return Err(MetricError::Unsupported(format));
    }
    let planes = frame.cpu_planes().ok_or(MetricError::NoCpuPlanes)?;
    let names: &[&'static str] = match format.planes().len() {
        _ if !format.is_yuv() && format.planes()[0].components == 1 => &["Y"],
        _ if format.is_yuv() => &["Y", "U", "V"],
        _ => &["R", "G", "B"],
    };
    let max = (1u32 << format.bit_depth()) - 1;
    let wide = format.sample_bytes() == 2;
    // P010 keeps its 10 bits in the high bits of each 16-bit sample.
    let shift = if format == PixelFormat::P010 { 6 } else { 0 };

    let mut out = Vec::with_capacity(names.len());
    for (p, layout) in format.planes().iter().enumerate() {
        let (w, h) = layout.size(frame.width, frame.height);
        let stride_samples = usize::from(layout.components);
        // Color components stored in this plane: alpha (the fourth packed component) is skipped.
        let count = usize::from(layout.components).min(names.len() - out.len());
        for c in 0..count {
            let mut samples = Vec::with_capacity((w * h) as usize);
            for y in 0..h as usize {
                // Frame::new checked every plane against the format.
                let row = planes[p].row(y).ok_or(MetricError::NoCpuPlanes)?;
                let n = w as usize * stride_samples;
                // Every `stride_samples`-th sample from `c` on, at native bit depth.
                if wide {
                    let words = row[..2 * n].as_chunks::<2>().0;
                    samples
                        .extend(words.iter().skip(c).step_by(stride_samples).map(|b| u16::from_le_bytes(*b) >> shift));
                } else {
                    samples.extend(row[..n].iter().skip(c).step_by(stride_samples).map(|&v| u16::from(v)));
                }
            }
            out.push(Component { name: names[out.len()], width: w, height: h, max, samples, format });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use nitpix_core::{FrameInfo, FrameStorage, Plane, Rational, Timestamp};

    use super::*;

    fn frame(format: PixelFormat, width: u32, height: u32, planes: Vec<Plane>) -> Frame {
        let info = FrameInfo { width, height, format, color: nitpix_core::ColorInfo::default() };
        Frame::new(Timestamp::new(0, Rational::new(1, 25).unwrap()), info, FrameStorage::Cpu(planes)).unwrap()
    }

    #[test]
    fn p010_is_split_and_shifted_to_10_bit() {
        let y: Vec<u8> = [1023u16 << 6, 0, 5 << 6, 7 << 6].iter().flat_map(|v| v.to_le_bytes()).collect();
        let uv: Vec<u8> = [100u16 << 6, 200 << 6].iter().flat_map(|v| v.to_le_bytes()).collect();
        let c = components(&frame(PixelFormat::P010, 2, 2, vec![Plane::new(y, 4), Plane::new(uv, 4)])).unwrap();
        assert_eq!(c.iter().map(|c| c.name).collect::<Vec<_>>(), ["Y", "U", "V"]);
        assert_eq!(c[0].samples, [1023, 0, 5, 7]);
        assert_eq!((c[1].samples.as_slice(), c[2].samples.as_slice()), (&[100u16][..], &[200u16][..]));
        assert_eq!(c[0].max, 1023);
    }

    #[test]
    fn rgba_drops_alpha() {
        let px = vec![10, 20, 30, 255, 11, 21, 31, 0];
        let c = components(&frame(PixelFormat::Rgba8, 2, 1, vec![Plane::new(px, 8)])).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(c[2].samples, [30, 31]);
        assert_eq!(c[2].name, "B");
    }
}
