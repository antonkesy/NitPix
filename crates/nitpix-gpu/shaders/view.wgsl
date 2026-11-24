// Draws one source (its display RGBA8 texture) into a view. CPU reference: src/view/reference.rs.
//
// - The mapping from framebuffer pixels to source pixels is affine: src = p * scale + offset,
//   with `scale` source pixels per screen pixel. Different source sizes are handled by the
//   caller choosing scale/offset per source (R-40).
// - scale <= 1 (magnified): nearest neighbour (R-08).
// - scale > 1 (minified): the exact area-weighted average of the source pixels the screen pixel
//   covers (D-07).
// - Pixel grid at >= 8x zoom (R-09).
// - An optional half-plane clip, for split views (R-06): pixels with dot(n, p) < d are not drawn.
// - Transparent pixels are composited over a checkerboard of 8 px squares (R-01).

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
    _pad: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the viewport.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn texel(x: i32, y: i32) -> vec4<f32> {
    return textureLoad(tex, vec2<i32>(x, y), 0);
}

fn linear_from_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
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
    var color: vec4<f32>;
    if (p.scale <= 1.0) {
        color = texel(i32(floor(src.x)), i32(floor(src.y)));
    } else {
        // The screen pixel covers [src - scale/2, src + scale/2) in source pixels; weight each
        // source pixel by the overlap, clamped to the image.
        let half = 0.5 * p.scale;
        let lo = max(src - vec2<f32>(half), vec2<f32>(0.0));
        let hi = min(src + vec2<f32>(half), p.src_size);
        var sum = vec4<f32>(0.0);
        var area = 0.0;
        for (var y = i32(floor(lo.y)); f32(y) < hi.y; y = y + 1) {
            let wy = min(hi.y, f32(y + 1)) - max(lo.y, f32(y));
            for (var x = i32(floor(lo.x)); f32(x) < hi.x; x = x + 1) {
                let wx = min(hi.x, f32(x + 1)) - max(lo.x, f32(x));
                sum = sum + texel(x, y) * (wx * wy);
                area = area + wx * wy;
            }
        }
        color = sum / area;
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
        color = vec4<f32>(linear_from_srgb(color.rgb), color.a);
    }
    return color;
}
