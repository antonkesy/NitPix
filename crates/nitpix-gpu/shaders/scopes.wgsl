// Scopes (R-42) and statistics (R-45) of a frame's normalized code values (the `codes` texture of
// crate::display: Y, U, V or R, G, B in 0..1). CPU reference: src/scopes/reference.rs. Each
// kernel file is prepended with this one.

struct Params {
    // Region in source pixels: [x0, x1) × [y0, y1).
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    // 1 for YUV (channels 1, 2 are Cb, Cr), 0 for RGB (Cb, Cr computed with BT.709 weights).
    yuv: u32,
    groups_x: u32,
    // Error histogram: bin = |Δ| · error_scale · 256, so one bin per code value step.
    error_scale: f32,
    _pad: u32,
}

@group(0) @binding(0) var<uniform> p: Params;

const BINS: u32 = 256u;

fn bin(v: f32) -> u32 {
    return min(u32(max(v, 0.0) * 256.0), BINS - 1u);
}

// Cb, Cr in 0..1 of a pixel's code values.
fn chroma(c: vec3<f32>) -> vec2<f32> {
    let y = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    let rgb = vec2<f32>((c.b - y) / 1.8556 + 0.5, (c.r - y) / 1.5748 + 0.5);
    return select(rgb, c.gb, p.yuv == 1u);
}
