//! CPU reference for `shaders/to_working.wgsl` (rule 9), and the per-pixel values the inspector
//! shows (R-38). Same math, same order of operations, in f32.

use nitpix_core::colorimetry::linearize;
use nitpix_core::{Frame, PixelFormat, Plane, f16_to_f32};

use super::DisplayConversion;

/// One pixel through the first conversion step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelColor {
    /// Normalized code values: Y, U, V (YUV, gray in Y) or R, G, B, and alpha.
    pub codes: [f32; 4],
    /// Nonlinear R'G'B' after the YUV matrix and range (0..1 nominal).
    pub encoded: [f32; 3],
    /// Relative linear light in the source primaries (1.0 = reference white).
    pub linear: [f32; 3],
    /// Relative linear light in BT.2020: what the `working` texture holds.
    pub working: [f32; 3],
    /// Alpha, 1.0 for formats without it.
    pub alpha: f32,
}

/// Converts pixel (x, y) like `to_working.wgsl`; `None` for frames without CPU planes.
#[must_use]
pub fn pixel(frame: &Frame, conversion: DisplayConversion, x: usize, y: usize) -> Option<PixelColor> {
    let planes = frame.cpu_planes()?;
    let format = frame.format;
    let (sx, sy) = format.planes().get(1).map_or((0, 0), |c| (c.shift_x, c.shift_y));
    let msb_shift = if format == PixelFormat::P010 { 6 } else { 0 };
    let wide = format.sample_bytes() == 2;
    let sample = |plane: usize, x: usize, y: usize, component: usize| -> f32 {
        let p = &planes[plane];
        let comps = usize::from(format.planes()[plane].components);
        let offset = y * p.stride() + (x * comps + component) * format.sample_bytes();
        let d = p.data();
        let v = if wide { u32::from(u16::from_le_bytes([d[offset], d[offset + 1]])) } else { u32::from(d[offset]) };
        (v >> msb_shift) as f32
    };
    let bits = format.bit_depth().min(16);
    let max = ((1u32 << bits) - 1) as f32;
    let (kr, kb) = conversion.coefficients();
    let ((y_off, y_range), (c_off, c_range)) = conversion.code_ranges(bits);
    let yuv_to_rgb = |y: f32, u: f32, v: f32| -> [f32; 3] {
        let yn = (y - y_off) / y_range;
        let cb = (u - c_off) / c_range;
        let cr = (v - c_off) / c_range;
        let r = yn + 2.0 * (1.0 - kr) * cr;
        let b = yn + 2.0 * (1.0 - kb) * cb;
        let g = (yn - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b]
    };
    let (cx, cy) = (x >> sx, y >> sy);
    let (encoded, alpha, codes) = match format {
        PixelFormat::Rgba16F | PixelFormat::Rgba32F => {
            let c = float_rgba(frame.format, &planes[0], x, y);
            ([c[0], c[1], c[2]], c[3], c)
        }
        PixelFormat::Rgb8 | PixelFormat::Rgba8 | PixelFormat::Rgb16 | PixelFormat::Rgba16 => {
            let c = |i| sample(0, x, y, i) / max;
            let a = if format.has_alpha() { c(3) } else { 1.0 };
            ([c(0), c(1), c(2)], a, [c(0), c(1), c(2), a])
        }
        f if !f.is_yuv() => {
            let yv = sample(0, x, y, 0);
            ([(yv - y_off) / y_range; 3], 1.0, [yv / max, yv / max, yv / max, 1.0])
        }
        _ => {
            let yv = sample(0, x, y, 0);
            let (u, v) = if planes.len() == 2 {
                (sample(1, cx, cy, 0), sample(1, cx, cy, 1))
            } else {
                (sample(1, cx, cy, 0), sample(2, cx, cy, 0))
            };
            (yuv_to_rgb(yv, u, v), 1.0, [yv / max, u / max, v / max, 1.0])
        }
    };
    let linear = linearize(conversion.transfer, encoded, conversion.luminance_weights());
    let working = conversion.to_working().apply(linear);
    Some(PixelColor { codes, encoded, linear, working, alpha })
}

fn float_rgba(format: PixelFormat, plane: &Plane, x: usize, y: usize) -> [f32; 4] {
    let d = plane.data();
    let base = y * plane.stride();
    match format {
        PixelFormat::Rgba16F => std::array::from_fn(|i| {
            let o = base + (x * 4 + i) * 2;
            f16_to_f32(u16::from_le_bytes([d[o], d[o + 1]]))
        }),
        _ => std::array::from_fn(|i| {
            let o = base + (x * 4 + i) * 4;
            f32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
        }),
    }
}
