// Draws one source into a view (CPU reference: src/view/reference.rs). Prepended with color.wgsl.
//
// - Mapping from framebuffer pixels to source pixels: src = p * scale + offset (R-08, R-40).
// - scale <= 1: nearest neighbour. scale > 1: the exact area-weighted average of the covered
//   source pixels, in linear light (D-07, D-62).
// - Display step (R-15): exposure, tone mapping (if peak > 0), BT.2020 -> display primaries,
//   clamp, sRGB encoding. Channel views (R-14) show one component as gray.
// - Transparent pixels over a checkerboard (R-01), pixel grid (R-09), split clipping (R-06).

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
    _pad0: u32,
    _pad1: u32,
    to_display: mat3x3<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var working: texture_2d<f32>;
@group(0) @binding(2) var codes: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the viewport.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let pos = frag.xy;
    if (p.clip_enabled == 1u && dot(p.clip_normal, pos) < p.clip_d) {
        discard;
    }
    let src = pos * p.scale + p.offset;
    if (src.x < 0.0 || src.y < 0.0 || src.x >= p.src_size.x || src.y >= p.src_size.y) {
        discard;
    }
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
    var out: vec3<f32>;
    var alpha = 1.0;
    switch p.channel {
        case 4u: {
            out = vec3<f32>(w.a);
        }
        case 5u: {
            out = vec3<f32>(c.r);
        }
        case 6u: {
            out = vec3<f32>(c.g);
        }
        case 7u: {
            out = vec3<f32>(c.b);
        }
        default: {
            var rgb = w.rgb * p.exposure;
            if (p.peak > 0.0) {
                rgb = tone_map(rgb, p.peak);
            }
            let disp = clamp(p.to_display * rgb, vec3<f32>(0.0), vec3<f32>(1.0));
            var lin = disp;
            switch p.channel {
                case 1u: {
                    lin = vec3<f32>(disp.r);
                }
                case 2u: {
                    lin = vec3<f32>(disp.g);
                }
                case 3u: {
                    lin = vec3<f32>(disp.b);
                }
                case 8u: {
                    lin = vec3<f32>(dot(vec3<f32>(0.2126, 0.7152, 0.0722), disp));
                }
                default: {
                    alpha = w.a;
                }
            }
            out = vec3<f32>(srgb_oetf(lin.r), srgb_oetf(lin.g), srgb_oetf(lin.b));
        }
    }
    var color = vec4<f32>(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0)), alpha);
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
