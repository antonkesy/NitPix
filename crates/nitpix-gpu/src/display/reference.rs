//! CPU reference for `shaders/to_display_uint.wgsl` and `shaders/to_display_float.wgsl` (rule 9).
//! Same math, same order of operations, in f32.

use nitpix_core::{Frame, PixelFormat};

use super::DisplayConversion;

/// Converts a CPU frame to tightly packed RGBA8, as the display shaders do.
pub fn to_rgba8(frame: &Frame, conversion: &DisplayConversion) -> Vec<u8> {
    let planes = frame.cpu_planes().expect("CPU frame");
    let format = frame.format;
    let (w, h) = (frame.width as usize, frame.height as usize);
    // Chroma subsampling, from the first chroma plane.
    let (sx, sy) = format.planes().get(1).map_or((0, 0), |c| (c.shift_x, c.shift_y));
    let msb_shift = if format == PixelFormat::P010 { 6 } else { 0 };
    let wide = format.sample_bytes() == 2;
    let sample = |plane: usize, x: usize, y: usize, component: usize| -> u32 {
        let p = &planes[plane];
        let comps = usize::from(format.planes()[plane].components);
        let offset = y * p.stride() + (x * comps + component) * format.sample_bytes();
        let d = p.data();
        let v = if wide { u32::from(u16::from_le_bytes([d[offset], d[offset + 1]])) } else { u32::from(d[offset]) };
        v >> msb_shift
    };
    let (kr, kb) = conversion.coefficients();
    let ((y_off, y_range), (c_off, c_range)) = conversion.code_ranges(format.bit_depth().min(16));
    let yuv_to_rgb = |y: f32, u: f32, v: f32| -> [f32; 3] {
        let yn = (y - y_off) / y_range;
        let cb = (u - c_off) / c_range;
        let cr = (v - c_off) / c_range;
        let r = yn + 2.0 * (1.0 - kr) * cr;
        let b = yn + 2.0 * (1.0 - kb) * cb;
        let g = (yn - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b]
    };

    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (x >> sx, y >> sy);
            let (rgb, a) = match format {
                PixelFormat::Rgba16F | PixelFormat::Rgba32F => {
                    let c = float_rgba(frame, x, y);
                    ([c[0], c[1], c[2]], c[3])
                }
                PixelFormat::Rgb8 | PixelFormat::Rgba8 | PixelFormat::Rgb16 | PixelFormat::Rgba16 => {
                    let max = ((1u32 << format.bit_depth()) - 1) as f32;
                    let c = |i| sample(0, x, y, i) as f32 / max;
                    let a = if format.has_alpha() { c(3) } else { 1.0 };
                    ([c(0), c(1), c(2)], a)
                }
                f if !f.is_yuv() => {
                    let g = (sample(0, x, y, 0) as f32 - y_off) / y_range;
                    ([g; 3], 1.0)
                }
                _ if planes.len() == 2 => {
                    let yv = sample(0, x, y, 0) as f32;
                    (yuv_to_rgb(yv, sample(1, cx, cy, 0) as f32, sample(1, cx, cy, 1) as f32), 1.0)
                }
                _ => {
                    let yv = sample(0, x, y, 0) as f32;
                    (yuv_to_rgb(yv, sample(1, cx, cy, 0) as f32, sample(2, cx, cy, 0) as f32), 1.0)
                }
            };
            out.extend(rgb.map(unorm8));
            out.push(unorm8(a));
        }
    }
    out
}

fn unorm8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn float_rgba(frame: &Frame, x: usize, y: usize) -> [f32; 4] {
    let plane = &frame.cpu_planes().unwrap()[0];
    let d = plane.data();
    let base = y * plane.stride();
    match frame.format {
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

/// IEEE 754 half to single precision.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let mant = f32::from(h & 0x3ff);
    sign * match exp {
        0 => mant * 2f32.powi(-24),
        31 => {
            if mant == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + mant / 1024.0) * 2f32.powi(e - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_decoding() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
    }
}
