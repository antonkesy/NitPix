// Draws one source into a view (CPU reference: src/view/reference.rs). Prepended with color.wgsl.
//
// - Mapping from framebuffer pixels to source pixels: src = p * scale + offset (R-08, R-40).
// - scale <= 1: nearest neighbour. scale > 1: the exact area-weighted average of the covered
//   source pixels, in linear light (D-07, D-62).
// - Display step (R-15): exposure, tone mapping (if peak > 0), BT.2020 -> display primaries,
//   clamp, sRGB encoding. Channel views (R-14) show one component as gray.
// - Transparent pixels over a checkerboard (R-01), pixel grid (R-09), split clipping (R-06).
// - Difference layers (R-17): both sources through the same display step, |A − B| per texel
//   (area-averaged below 1×), amplified, as a color or a heat map.

struct Params {
    offset: vec2<f32>,
    src_size: vec2<f32>,
    clip_normal: vec2<f32>,
    scale: f32,
    clip_d: f32,
    clip_enabled: u32,
    grid: u32,
    // 1 if the framebuffer is sRGB: write linear values so the hardware encode restores them.
    srgb_target: u32,
    // 0 color, 1 R, 2 G, 3 B, 4 A, 5 Y, 6 U, 7 V, 8 luma (see `Channel`).
    channel: u32,
    exposure: f32,
    // Relative peak that tone mapping maps to white; 0 turns it off.
    peak: f32,
    // 0 image; difference: 1 color, 2 heat map, 3 signed, 4 squared, 5 relative, 6 SSIM map,
    // 7 FLIP map.
    diff_mode: u32,
    amplify: f32,
    to_display: mat3x3<f32>,
    // Metric map texel (i, j) belongs to source position (i, j) · map_scale + map_offset.
    map_scale: f32,
    map_offset: f32,
    _pad2: u32,
    _pad3: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var working: texture_2d<f32>;
@group(0) @binding(2) var codes: texture_2d<f32>;
@group(0) @binding(3) var working_b: texture_2d<f32>;
@group(0) @binding(4) var codes_b: texture_2d<f32>;
@group(0) @binding(5) var metric_map: texture_2d<f32>;

// The metric map's value nearest to source texel `t` (R-44).
fn map_value(t: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(metric_map));
    let i = floor((vec2<f32>(t) + 0.5 - p.map_offset) / p.map_scale + 0.5);
    return textureLoad(metric_map, clamp(vec2<i32>(i), vec2<i32>(0), size - 1), 0).r;
}

// The display value of one pixel's working and code values: encoded RGB and the alpha to
// composite with (CPU reference: `display`). If chains and one return, no switch: FXC (DX12)
// fails on switches with returns inside the loops below.
fn display_value(w: vec4<f32>, c: vec4<f32>) -> vec4<f32> {
    let ch = p.channel;
    var out: vec4<f32>;
    if (ch == 4u) {
        out = vec4<f32>(vec3<f32>(w.a), 1.0);
    } else if (ch == 5u) {
        out = vec4<f32>(vec3<f32>(c.r), 1.0);
    } else if (ch == 6u) {
        out = vec4<f32>(vec3<f32>(c.g), 1.0);
    } else if (ch == 7u) {
        out = vec4<f32>(vec3<f32>(c.b), 1.0);
    } else {
        var rgb = w.rgb * p.exposure;
        if (p.peak > 0.0) {
            rgb = tone_map(rgb, p.peak);
        }
        let disp = clamp(p.to_display * rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        var lin = disp;
        var alpha = w.a;
        if (ch == 1u) {
            lin = vec3<f32>(disp.r);
            alpha = 1.0;
        } else if (ch == 2u) {
            lin = vec3<f32>(disp.g);
            alpha = 1.0;
        } else if (ch == 3u) {
            lin = vec3<f32>(disp.b);
            alpha = 1.0;
        } else if (ch == 8u) {
            lin = vec3<f32>(dot(vec3<f32>(0.2126, 0.7152, 0.0722), disp));
            alpha = 1.0;
        }
        out = vec4<f32>(srgb_oetf(lin.r), srgb_oetf(lin.g), srgb_oetf(lin.b), alpha);
    }
    return out;
}

// The difference of display(A) and display(B) at one texel (R-17, R-43): |Δ| per channel for the
// color and heat-map modes, otherwise a scalar in x: luma of A − B (signed), the largest squared
// channel difference, or the largest difference relative to A.
fn texel_difference(t: vec2<i32>) -> vec3<f32> {
    // One return and no early exits: FXC (DX12) mis-compiles those inside the loops (D-83).
    var v = vec3<f32>(0.0);
    if (p.diff_mode == 6u) {
        v = vec3<f32>(1.0 - map_value(t), 0.0, 0.0);
    } else if (p.diff_mode == 7u) {
        v = vec3<f32>(map_value(t), 0.0, 0.0);
    } else {
        let a = display_value(textureLoad(working, t, 0), textureLoad(codes, t, 0));
        let b = display_value(textureLoad(working_b, t, 0), textureLoad(codes_b, t, 0));
        let d = a.rgb - b.rgb;
        let ad = abs(d);
        v = ad;
        if (p.diff_mode == 3u) {
            v = vec3<f32>(dot(vec3<f32>(0.2126, 0.7152, 0.0722), d), 0.0, 0.0);
        } else if (p.diff_mode == 4u) {
            let sq = ad * ad;
            v = vec3<f32>(max(sq.r, max(sq.g, sq.b)), 0.0, 0.0);
        } else if (p.diff_mode == 5u) {
            let rel = ad / (abs(a.rgb) + vec3<f32>(0.01));
            v = vec3<f32>(max(rel.r, max(rel.g, rel.b)), 0.0, 0.0);
        }
    }
    return v;
}

// Blue for negative, black for zero, red for positive, for −1..1.
fn diverging(v: f32) -> vec3<f32> {
    return vec3<f32>(clamp(v, 0.0, 1.0), 0.0, clamp(-v, 0.0, 1.0));
}

// Black, red, yellow, white for 0..1.
fn heat(v: f32) -> vec3<f32> {
    let t = clamp(v, 0.0, 1.0) * 3.0;
    return clamp(vec3<f32>(t, t - 1.0, t - 2.0), vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the viewport.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let pos = frag.xy;
    let src = pos * p.scale + p.offset;
    let clipped = p.clip_enabled == 1u && dot(p.clip_normal, pos) < p.clip_d;
    let outside = src.x < 0.0 || src.y < 0.0 || src.x >= p.src_size.x || src.y >= p.src_size.y;
    // FXC (DX12) fails on a discard ahead of the loops in `shade`, so it comes last.
    let visible = !clipped && !outside;
    var color = vec4<f32>(0.0);
    if (visible) {
        color = shade(pos, src);
    }
    if (!visible) {
        discard;
    }
    return color;
}

// The color of a visible framebuffer pixel at `pos`, showing source position `src`.
fn shade(pos: vec2<f32>, src: vec2<f32>) -> vec4<f32> {
    var color: vec4<f32>;
    if (p.diff_mode != 0u) {
        var d: vec3<f32>;
        if (p.scale <= 1.0) {
            d = texel_difference(vec2<i32>(floor(src)));
        } else {
            let half = 0.5 * p.scale;
            let lo = max(src - vec2<f32>(half), vec2<f32>(0.0));
            let hi = min(src + vec2<f32>(half), p.src_size);
            var sum = vec3<f32>(0.0);
            var area = 0.0;
            for (var y = i32(floor(lo.y)); f32(y) < hi.y; y = y + 1) {
                let wy = min(hi.y, f32(y + 1)) - max(lo.y, f32(y));
                for (var x = i32(floor(lo.x)); f32(x) < hi.x; x = x + 1) {
                    let wx = min(hi.x, f32(x + 1)) - max(lo.x, f32(x));
                    sum = sum + texel_difference(vec2<i32>(x, y)) * (wx * wy);
                    area = area + wx * wy;
                }
            }
            d = sum / area;
        }
        d = d * p.amplify;
        if (p.diff_mode == 1u) {
            color = vec4<f32>(clamp(d, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
        } else if (p.diff_mode == 2u) {
            color = vec4<f32>(heat(max(d.r, max(d.g, d.b))), 1.0);
        } else if (p.diff_mode == 3u) {
            color = vec4<f32>(diverging(d.x), 1.0);
        } else if (p.diff_mode == 7u) {
            color = vec4<f32>(MAGMA[u32(clamp(d.x, 0.0, 1.0) * 255.0 + 0.5)], 1.0);
        } else {
            color = vec4<f32>(heat(d.x), 1.0);
        }
    } else {
        // Code values are only shown by the Y, U and V channel views; minified views read every
        // covered texel each frame, so skip the second texture otherwise.
        let use_codes = p.channel >= 5u && p.channel <= 7u;
        var w: vec4<f32>;
        var c = vec4<f32>(0.0);
        if (p.scale <= 1.0) {
            let t = vec2<i32>(floor(src));
            w = textureLoad(working, t, 0);
            if (use_codes) {
                c = textureLoad(codes, t, 0);
            }
        } else {
            let half = 0.5 * p.scale;
            let lo = max(src - vec2<f32>(half), vec2<f32>(0.0));
            let hi = min(src + vec2<f32>(half), p.src_size);
            var sw = vec4<f32>(0.0);
            var sc = vec4<f32>(0.0);
            var area = 0.0;
            for (var y = i32(floor(lo.y)); f32(y) < hi.y; y = y + 1) {
                let wy = min(hi.y, f32(y + 1)) - max(lo.y, f32(y));
                for (var x = i32(floor(lo.x)); f32(x) < hi.x; x = x + 1) {
                    let wx = min(hi.x, f32(x + 1)) - max(lo.x, f32(x));
                    sw = sw + textureLoad(working, vec2<i32>(x, y), 0) * (wx * wy);
                    if (use_codes) {
                        sc = sc + textureLoad(codes, vec2<i32>(x, y), 0) * (wx * wy);
                    }
                    area = area + wx * wy;
                }
            }
            w = sw / area;
            c = sc / area;
        }
        let v = display_value(w, c);
        color = vec4<f32>(clamp(v.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), v.a);
    }
    if (color.a < 1.0) {
        let cell = vec2<i32>(floor(pos / 8.0));
        let checker = select(vec3<f32>(0.4), vec3<f32>(0.6), ((cell.x + cell.y) & 1) == 0);
        color = vec4<f32>(mix(checker, color.rgb, color.a), 1.0);
    }
    if (p.grid == 1u) {
        // Darken the first screen pixel after each source pixel boundary: 1 px lines.
        let f = fract(src);
        if (f.x < p.scale || f.y < p.scale) {
            color = vec4<f32>(color.rgb * 0.6, color.a);
        }
    }
    if (p.srgb_target == 1u) {
        color = vec4<f32>(srgb_eotf(color.r), srgb_eotf(color.g), srgb_eotf(color.b), color.a);
    }
    return color;
}
