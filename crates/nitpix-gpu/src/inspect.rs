//! What the pixel inspector shows for one pixel of one source (R-10, R-38), computed on the CPU
//! with the same references the display shaders are tested against.

use nitpix_core::colorimetry::white_nits;
use nitpix_core::{Frame, PlaneSample, Sample};

use crate::display::{DisplayConversion, reference as display_reference};
use crate::view::{DisplaySettings, reference as view_reference};

#[derive(Clone, Debug, PartialEq)]
pub struct Inspection {
    pub x: u32,
    pub y: u32,
    /// Raw samples per plane at native bit depth, with the chroma sample used.
    pub samples: Vec<PlaneSample>,
    /// The samples divided by the largest code value (floats as they are).
    pub normalized: Vec<Vec<f32>>,
    /// Relative linear light in the source's primaries (1.0 = reference white).
    pub linear: [f32; 3],
    /// Luminance in cd/m² (reference white is 100 for SDR, 203 for PQ/HLG).
    pub nits: f32,
    /// What the view shows for this pixel, 0..255 (before checkerboard and grid).
    pub display: [u8; 3],
    pub alpha: f32,
}

/// Inspects pixel (x, y) of `frame`, converted with `conversion` and shown with `settings`.
pub fn inspect(
    frame: &Frame,
    conversion: &DisplayConversion,
    settings: &DisplaySettings,
    x: u32,
    y: u32,
) -> Option<Inspection> {
    let samples = frame.samples_at(x, y)?;
    let max = ((1u64 << frame.format.bit_depth().min(32)) - 1) as f32;
    let normalized = samples
        .iter()
        .map(|s| {
            s.values
                .iter()
                .map(|v| match v {
                    Sample::Int(v) => *v as f32 / max,
                    Sample::Float(f) => *f,
                })
                .collect()
        })
        .collect();
    let color = display_reference::pixel(frame, conversion, x as usize, y as usize);
    let w = conversion.luminance_weights();
    let luminance = w[0] * color.linear[0] + w[1] * color.linear[1] + w[2] * color.linear[2];
    let working = [color.working[0], color.working[1], color.working[2], color.alpha];
    let (display, _) = view_reference::display(working, color.codes, settings);
    Some(Inspection {
        x,
        y,
        samples,
        normalized,
        linear: color.linear,
        nits: luminance * white_nits(conversion.transfer),
        display: display.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
        alpha: color.alpha,
    })
}

/// Raw values of `plane` (first component) around (x, y) in a `size` × `size` grid, in that
/// plane's own coordinates; `None` outside the plane (R-38).
pub fn neighbourhood(frame: &Frame, plane: usize, x: u32, y: u32, size: u32) -> Vec<Vec<Option<Sample>>> {
    let layout = frame.format.planes()[plane];
    let (cx, cy) = (i64::from(x >> layout.shift_x), i64::from(y >> layout.shift_y));
    let (pw, ph) = frame.format.plane_size(plane, frame.width, frame.height).unwrap_or_default();
    let half = i64::from(size / 2);
    (cy - half..=cy + half)
        .map(|py| {
            (cx - half..=cx + half)
                .map(|px| {
                    if px < 0 || py < 0 || px >= i64::from(pw) || py >= i64::from(ph) {
                        return None;
                    }
                    // A pixel whose sample in this plane is (px, py).
                    let (fx, fy) = ((px as u32) << layout.shift_x, (py as u32) << layout.shift_y);
                    frame.samples_at(fx, fy).map(|s| s[plane].values[0])
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nitpix_core::{ColorInfo, FrameInfo, FrameStorage, PixelFormat, Plane, Rational, Timestamp};

    fn gray_ramp() -> Frame {
        let info = FrameInfo { width: 4, height: 3, format: PixelFormat::Gray8, color: ColorInfo::default() };
        let data: Vec<u8> = (0..12).collect();
        Frame::new(Timestamp::new(0, Rational::new(1, 1).unwrap()), info, FrameStorage::Cpu(vec![Plane::new(data, 4)]))
            .unwrap()
    }

    #[test]
    fn r_38_neighbourhood_marks_outside_samples() {
        let frame = gray_ramp();
        let n = neighbourhood(&frame, 0, 0, 1, 5);
        assert_eq!(n.len(), 5);
        assert_eq!(n[2][2], Some(Sample::Int(4)));
        assert_eq!(n[2][3], Some(Sample::Int(5)));
        assert_eq!(n[2][1], None, "left of the image");
        assert_eq!(n[0][2], None, "above the image");
    }

    #[test]
    fn r_38_normalized_and_nits() {
        let frame = gray_ramp();
        let conversion = DisplayConversion::for_frame(frame.format, &frame.color);
        let i = inspect(&frame, &conversion, &DisplaySettings::default(), 3, 2).unwrap();
        assert_eq!(i.samples[0].values, vec![Sample::Int(11)]);
        assert!((i.normalized[0][0] - 11.0 / 255.0).abs() < 1e-6);
        // Gray 11 is below limited-range black (16): clamped to 0 light.
        assert_eq!(i.nits, 0.0);
    }
}
