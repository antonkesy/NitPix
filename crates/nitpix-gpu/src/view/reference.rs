//! CPU reference for `shaders/view.wgsl` (rule 9).

use super::ViewLayer;

/// The color the view shader writes at framebuffer pixel center `pos`, or `None` where it
/// discards. `rgba` is the source's display texture, tightly packed RGBA8.
pub fn shade(rgba: &[u8], layer: &ViewLayer, pos: [f32; 2], srgb_target: bool) -> Option<[f32; 4]> {
    if layer.clip.is_some_and(|clip| !clip.contains(pos)) {
        return None;
    }
    let [w, h] = layer.src_size.map(|v| v as f32);
    let src = [pos[0] * layer.scale + layer.offset[0], pos[1] * layer.scale + layer.offset[1]];
    if src[0] < 0.0 || src[1] < 0.0 || src[0] >= w || src[1] >= h {
        return None;
    }
    let texel = |x: i32, y: i32| -> [f32; 4] {
        let i = (y as usize * layer.src_size[0] as usize + x as usize) * 4;
        std::array::from_fn(|c| f32::from(rgba[i + c]) / 255.0)
    };
    let mut color = if layer.scale <= 1.0 {
        texel(src[0].floor() as i32, src[1].floor() as i32)
    } else {
        let half = 0.5 * layer.scale;
        let lo = [(src[0] - half).max(0.0), (src[1] - half).max(0.0)];
        let hi = [(src[0] + half).min(w), (src[1] + half).min(h)];
        let mut sum = [0.0f32; 4];
        let mut area = 0.0f32;
        let mut y = lo[1].floor() as i32;
        while (y as f32) < hi[1] {
            let wy = hi[1].min((y + 1) as f32) - lo[1].max(y as f32);
            let mut x = lo[0].floor() as i32;
            while (x as f32) < hi[0] {
                let wx = hi[0].min((x + 1) as f32) - lo[0].max(x as f32);
                let t = texel(x, y);
                for c in 0..4 {
                    sum[c] += t[c] * wx * wy;
                }
                area += wx * wy;
                x += 1;
            }
            y += 1;
        }
        sum.map(|s| s / area)
    };
    if color[3] < 1.0 {
        let cell = [(pos[0] / 8.0).floor() as i32, (pos[1] / 8.0).floor() as i32];
        let checker = if (cell[0] + cell[1]) & 1 == 0 { 0.6 } else { 0.4 };
        let alpha = color[3];
        for c in &mut color[..3] {
            *c = checker + (*c - checker) * alpha;
        }
        color[3] = 1.0;
    }
    if layer.grid {
        let f = [src[0].fract(), src[1].fract()];
        if f[0] < layer.scale || f[1] < layer.scale {
            for c in &mut color[..3] {
                *c *= 0.6;
            }
        }
    }
    if srgb_target {
        for c in &mut color[..3] {
            *c = if *c <= 0.04045 { *c / 12.92 } else { ((*c + 0.055) / 1.055).powf(2.4) };
        }
    }
    Some(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::HalfPlane;

    fn layer(scale: f32) -> ViewLayer {
        ViewLayer { scale, offset: [0.0, 0.0], src_size: [2, 2], clip: None, grid: false }
    }

    const CHECKER: [u8; 16] = [0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255];

    #[test]
    fn r_08_nearest_when_magnified() {
        let l = layer(0.25); // 4x zoom
        assert_eq!(shade(&CHECKER, &l, [0.5, 0.5], false), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(shade(&CHECKER, &l, [4.5, 0.5], false), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(shade(&CHECKER, &l, [8.5, 0.5], false), None);
    }

    #[test]
    fn d_07_area_average_when_minified() {
        // One screen pixel covering the whole 2x2 checker averages to 50 % gray.
        let l = layer(2.0);
        let c = shade(&CHECKER, &l, [0.5, 0.5], false).unwrap();
        assert!((c[0] - 0.5).abs() < 1e-6 && c[3] == 1.0, "{c:?}");
    }

    #[test]
    fn r_06_clip_discards_the_other_side() {
        let mut l = layer(0.25);
        l.clip = Some(HalfPlane { normal: [1.0, 0.0], d: 4.0 });
        assert_eq!(shade(&CHECKER, &l, [3.5, 0.5], false), None);
        assert!(shade(&CHECKER, &l, [4.5, 0.5], false).is_some());
    }

    #[test]
    fn r_01_alpha_over_checkerboard() {
        let half = [255u8, 255, 255, 128];
        let l = ViewLayer { scale: 1.0, offset: [0.0, 0.0], src_size: [1, 1], clip: None, grid: false };
        let c = shade(&half, &l, [0.5, 0.5], false).unwrap();
        // White at ~50 % over the light square (0.6).
        assert!((c[0] - (0.6 + 0.4 * 128.0 / 255.0)).abs() < 1e-6 && c[3] == 1.0, "{c:?}");
    }

    #[test]
    fn r_09_grid_darkens_pixel_edges() {
        let mut l = layer(1.0 / 16.0);
        l.grid = true;
        let edge = shade(&CHECKER, &l, [16.5, 8.5], false).unwrap();
        let inside = shade(&CHECKER, &l, [24.5, 8.5], false).unwrap();
        assert!(edge[0] < inside[0], "{edge:?} vs {inside:?}");
    }
}
