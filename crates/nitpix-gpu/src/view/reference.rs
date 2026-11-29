//! CPU reference for `shaders/view.wgsl` (rule 9).

#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::while_float,
    reason = "mirrors the shader's i32 and f32 arithmetic step for step"
)]

use nitpix_core::colorimetry::{srgb_eotf, srgb_oetf, tone_map};

use super::{Channel, DiffMode, DisplaySettings, ViewLayer, working_to_display};

/// A source's two textures as the view shader sees them, one `[f32; 4]` per pixel.
#[derive(Debug)]
pub struct Textures<'a> {
    /// Relative linear BT.2020 light and alpha.
    pub working: &'a [[f32; 4]],
    /// Normalized code values and alpha.
    pub codes: &'a [[f32; 4]],
}

/// The display value of one source pixel's working/code values (no grid, no checkerboard): what
/// the inspector reports as display RGB, 0..1 (R-38). Also returns the alpha to composite with.
pub fn display(working: [f32; 4], codes: [f32; 4], settings: &DisplaySettings) -> ([f32; 3], f32) {
    match settings.channel {
        Channel::A => ([working[3]; 3], 1.0),
        Channel::Y => ([codes[0]; 3], 1.0),
        Channel::U => ([codes[1]; 3], 1.0),
        Channel::V => ([codes[2]; 3], 1.0),
        channel => {
            let exposure = 2f32.powf(settings.exposure_ev);
            let mut rgb = [working[0], working[1], working[2]].map(|v| v * exposure);
            if let Some(peak) = settings.tone_map_peak.filter(|&p| p > 0.0) {
                rgb = tone_map(rgb, peak);
            }
            let disp = working_to_display().apply(rgb).map(|v| v.clamp(0.0, 1.0));
            let (lin, alpha) = match channel {
                Channel::R => ([disp[0]; 3], 1.0),
                Channel::G => ([disp[1]; 3], 1.0),
                Channel::B => ([disp[2]; 3], 1.0),
                Channel::Luma => ([0.2126 * disp[0] + 0.7152 * disp[1] + 0.0722 * disp[2]; 3], 1.0),
                _ => (disp, working[3]),
            };
            (lin.map(srgb_oetf), alpha)
        }
    }
}

/// A metric map as the view shader sees it (see `crate::maps::MetricMap`).
#[derive(Debug)]
pub struct MapValues<'a> {
    /// `width × height` values, row by row.
    pub values: &'a [f32],
    /// Width in values.
    pub width: u32,
    /// Height in values.
    pub height: u32,
    /// Source pixels per map value.
    pub scale: f32,
    /// Source position of the first value's center.
    pub offset: f32,
}

impl MapValues<'_> {
    /// The value nearest to source texel `(x, y)` (see `map_value` in `view.wgsl`).
    fn at(&self, x: i32, y: i32) -> f32 {
        let index = |t: i32, n: u32| {
            let i = ((t as f32 + 0.5 - self.offset) / self.scale + 0.5).floor() as i32;
            i.clamp(0, n as i32 - 1) as usize
        };
        self.values[index(y, self.height) * self.width as usize + index(x, self.width)]
    }
}

/// Blue for negative, black for zero, red for positive, for −1..1.
#[must_use]
pub fn diverging(v: f32) -> [f32; 3] {
    [v.clamp(0.0, 1.0), 0.0, (-v).clamp(0.0, 1.0)]
}

/// The per-texel value of a difference mode (see `texel_difference` in `view.wgsl`).
fn texel_difference(a: [f32; 3], b: [f32; 3], mode: DiffMode) -> [f32; 3] {
    let d: [f32; 3] = std::array::from_fn(|c| a[c] - b[c]);
    let ad = d.map(f32::abs);
    let max = |v: [f32; 3]| v[0].max(v[1]).max(v[2]);
    match mode {
        DiffMode::Color | DiffMode::Heatmap => ad,
        DiffMode::Signed => [0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2], 0.0, 0.0],
        DiffMode::Squared => [max(ad.map(|v| v * v)), 0.0, 0.0],
        DiffMode::Relative => [max(std::array::from_fn(|c| ad[c] / (a[c].abs() + 0.01))), 0.0, 0.0],
        DiffMode::SsimMap | DiffMode::FlipMap => unreachable!("maps are read in shade"),
    }
}

/// Black, red, yellow, white for 0..1.
#[must_use]
pub fn heat(v: f32) -> [f32; 3] {
    let t = v.clamp(0.0, 1.0) * 3.0;
    [t.clamp(0.0, 1.0), (t - 1.0).clamp(0.0, 1.0), (t - 2.0).clamp(0.0, 1.0)]
}

/// The color the view shader writes at framebuffer pixel center `pos`, or `None` where it
/// discards. `other` is the second source of a difference layer.
#[must_use]
pub fn shade(
    textures: &Textures<'_>,
    other: Option<&Textures<'_>>,
    map: Option<&MapValues<'_>>,
    layer: &ViewLayer,
    pos: [f32; 2],
    srgb_target: bool,
) -> Option<[f32; 4]> {
    if layer.clip.is_some_and(|clip| !clip.contains(pos)) {
        return None;
    }
    let [w, h] = layer.src_size.map(|v| v as f32);
    let src = [pos[0] * layer.scale + layer.offset[0], pos[1] * layer.scale + layer.offset[1]];
    if src[0] < 0.0 || src[1] < 0.0 || src[0] >= w || src[1] >= h {
        return None;
    }
    let at = |x: i32, y: i32| (y as usize) * layer.src_size[0] as usize + x as usize;
    // Area weights of the covered texels: one texel at or above 1×.
    let texels = || -> Vec<(usize, f32)> {
        if layer.scale <= 1.0 {
            return vec![(at(src[0].floor() as i32, src[1].floor() as i32), 1.0)];
        }
        let half = 0.5 * layer.scale;
        let lo = [(src[0] - half).max(0.0), (src[1] - half).max(0.0)];
        let hi = [(src[0] + half).min(w), (src[1] + half).min(h)];
        let mut out = Vec::new();
        let mut y = lo[1].floor() as i32;
        while (y as f32) < hi[1] {
            let wy = hi[1].min((y + 1) as f32) - lo[1].max(y as f32);
            let mut x = lo[0].floor() as i32;
            while (x as f32) < hi[0] {
                out.push((at(x, y), (hi[0].min((x + 1) as f32) - lo[0].max(x as f32)) * wy));
                x += 1;
            }
            y += 1;
        }
        out
    };
    if let (Some(diff), Some(other)) = (layer.difference, other) {
        let (mut sum, mut area) = ([0.0f32; 3], 0.0f32);
        for (i, weight) in texels() {
            let (x, y) = ((i % layer.src_size[0] as usize) as i32, (i / layer.src_size[0] as usize) as i32);
            // Without a map the shader reads its zeroed 1×1 stand-in.
            let map_value = || map.map_or(0.0, |m| m.at(x, y));
            let v = match diff.mode {
                DiffMode::SsimMap => [1.0 - map_value(), 0.0, 0.0],
                DiffMode::FlipMap => [map_value(), 0.0, 0.0],
                mode => {
                    let (a, _) = display(textures.working[i], textures.codes[i], &layer.display);
                    let (b, _) = display(other.working[i], other.codes[i], &layer.display);
                    texel_difference(a, b, mode)
                }
            };
            for c in 0..3 {
                sum[c] += v[c] * weight;
            }
            area += weight;
        }
        let d = sum.map(|v| v / area * diff.amplify);
        let rgb = match diff.mode {
            DiffMode::Color => d.map(|v| v.clamp(0.0, 1.0)),
            DiffMode::Heatmap => heat(d[0].max(d[1]).max(d[2])),
            DiffMode::Signed => diverging(d[0]),
            DiffMode::Squared | DiffMode::Relative | DiffMode::SsimMap => heat(d[0]),
            DiffMode::FlipMap => super::magma::MAGMA[(d[0].clamp(0.0, 1.0) * 255.0 + 0.5) as usize],
        };
        let mut color = [rgb[0], rgb[1], rgb[2], 1.0];
        finish(&mut color, layer, pos, src, srgb_target);
        return Some(color);
    }
    let (mut sw, mut sc, mut area) = ([0.0f32; 4], [0.0f32; 4], 0.0f32);
    for (i, weight) in texels() {
        for c in 0..4 {
            sw[c] += textures.working[i][c] * weight;
            sc[c] += textures.codes[i][c] * weight;
        }
        area += weight;
    }
    let (working, codes) = (sw.map(|v| v / area), sc.map(|v| v / area));
    let (rgb, alpha) = display(working, codes, &layer.display);
    let mut color = [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0), alpha];
    finish(&mut color, layer, pos, src, srgb_target);
    Some(color)
}

/// Checkerboard under transparent pixels, the pixel grid and the framebuffer encoding.
fn finish(color: &mut [f32; 4], layer: &ViewLayer, pos: [f32; 2], src: [f32; 2], srgb_target: bool) {
    if color[3] < 1.0 {
        let cell = [(pos[0] / 8.0).floor() as i32, (pos[1] / 8.0).floor() as i32];
        let checker = if (cell[0] + cell[1]) & 1 == 0 { 0.6 } else { 0.4 };
        let a = color[3];
        for c in &mut color[..3] {
            *c = checker + (*c - checker) * a;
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
            *c = srgb_eotf(*c);
        }
    }
}

#[cfg(test)]
mod tests {
    // Clippy versions differ on float compares in assert_eq!, so this is an allow, not an expect.
    #![allow(clippy::float_cmp, reason = "the tests compare values that are exact by construction")]

    use super::*;
    use crate::view::HalfPlane;

    fn layer(scale: f32) -> ViewLayer {
        ViewLayer {
            scale,
            offset: [0.0, 0.0],
            src_size: [2, 2],
            clip: None,
            grid: false,
            display: DisplaySettings::default(),
            difference: None,
        }
    }

    // Linear black and white in a 2×2 checker; codes mirror it.
    const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
    const CHECKER: [[f32; 4]; 4] = [BLACK, WHITE, WHITE, BLACK];

    fn textures() -> Textures<'static> {
        Textures { working: &CHECKER, codes: &CHECKER }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn r_08_nearest_when_magnified() {
        let l = layer(0.25);
        assert!(close(shade(&textures(), None, None, &l, [0.5, 0.5], false).unwrap(), BLACK));
        assert!(close(shade(&textures(), None, None, &l, [4.5, 0.5], false).unwrap(), WHITE));
        assert_eq!(shade(&textures(), None, None, &l, [8.5, 0.5], false), None);
    }

    #[test]
    fn d_07_area_average_is_in_linear_light() {
        // Half black, half white averages to linear 0.5, which sRGB encodes to ~0.735.
        let c = shade(&textures(), None, None, &layer(2.0), [0.5, 0.5], false).unwrap();
        assert!((c[0] - srgb_oetf(0.5)).abs() < 1e-5, "{c:?}");
    }

    #[test]
    fn r_15_exposure_and_tone_mapping() {
        let mut l = layer(0.25);
        l.display.exposure_ev = -1.0;
        let c = shade(&textures(), None, None, &l, [4.5, 0.5], false).unwrap();
        assert!((c[0] - srgb_oetf(0.5)).abs() < 1e-5);
        // A highlight at 4× reference white maps to white with tone mapping at peak 4.
        let bright = [[4.0, 4.0, 4.0, 1.0]; 4];
        let t = Textures { working: &bright, codes: &bright };
        l.display = DisplaySettings { tone_map_peak: Some(4.0), ..Default::default() };
        assert!(close(shade(&t, None, None, &l, [0.5, 0.5], false).unwrap(), WHITE));
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "a channel view repeats the same value exactly")]
    fn r_14_channels() {
        let px = [[0.2, 0.5, 0.8, 0.25]; 4];
        let codes = [[0.1, 0.3, 0.7, 0.25]; 4];
        let t = Textures { working: &px, codes: &codes };
        let mut l = layer(1.0);
        for (channel, expected) in [(Channel::Y, 0.1), (Channel::U, 0.3), (Channel::V, 0.7), (Channel::A, 0.25)] {
            l.display.channel = channel;
            let c = shade(&t, None, None, &l, [0.5, 0.5], false).unwrap();
            assert!((c[0] - expected).abs() < 1e-6 && c[0] == c[2] && c[3] == 1.0, "{channel:?}: {c:?}");
        }
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "the composited result is opaque exactly")]
    fn r_01_alpha_over_checkerboard() {
        let half = [[1.0, 1.0, 1.0, 0.5]; 1];
        let t = Textures { working: &half, codes: &half };
        let l = ViewLayer { src_size: [1, 1], ..layer(1.0) };
        let c = shade(&t, None, None, &l, [0.5, 0.5], false).unwrap();
        assert!((c[0] - 0.8).abs() < 1e-6 && c[3] == 1.0, "{c:?}");
    }

    #[test]
    fn r_06_clip_discards_the_other_side() {
        let mut l = layer(0.25);
        l.clip = Some(HalfPlane { normal: [1.0, 0.0], d: 4.0 });
        assert_eq!(shade(&textures(), None, None, &l, [3.5, 0.5], false), None);
        assert!(shade(&textures(), None, None, &l, [4.5, 0.5], false).is_some());
    }

    #[test]
    fn r_09_grid_darkens_pixel_edges() {
        let mut l = layer(1.0 / 16.0);
        l.grid = true;
        let edge = shade(&textures(), None, None, &l, [16.5, 8.5], false).unwrap();
        let inside = shade(&textures(), None, None, &l, [24.5, 8.5], false).unwrap();
        assert!(edge[0] < inside[0], "{edge:?} vs {inside:?}");
    }

    #[test]
    fn r_17_difference_is_amplified_and_mapped() {
        let a = [[0.5, 0.5, 0.5, 1.0]; 4];
        let b = [[0.5, 0.5, 0.48, 1.0]; 4];
        let (ta, tb) = (Textures { working: &a, codes: &a }, Textures { working: &b, codes: &b });
        let mut l = layer(1.0);
        l.difference = Some(crate::view::Difference { mode: DiffMode::Color, amplify: 16.0 });
        let c = shade(&ta, Some(&tb), None, &l, [0.5, 0.5], false).unwrap();
        let encode = |v: [f32; 3]| working_to_display().apply(v).map(|x| srgb_oetf(x.clamp(0.0, 1.0)));
        let (ea, eb) = (encode([0.5, 0.5, 0.5]), encode([0.5, 0.5, 0.48]));
        for ch in 0..3 {
            let expected = (16.0 * (ea[ch] - eb[ch]).abs()).min(1.0);
            assert!((c[ch] - expected).abs() < 1e-5, "{c:?} channel {ch}: {expected}");
        }
        // Identical sources are black in the heat map, whatever the amplification.
        l.difference = Some(crate::view::Difference { mode: DiffMode::Heatmap, amplify: 256.0 });
        assert_eq!(shade(&ta, Some(&ta), None, &l, [0.5, 0.5], false).unwrap(), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(heat(0.5), [1.0, 0.5, 0.0]);
    }
}
