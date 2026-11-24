// Decoded planes -> two textures (CPU reference: src/display/reference.rs):
// - `working`: relative linear light in BT.2020 primaries (D-03, D-62), for display;
// - `codes`: the normalized code values (Y, U, V or R, G, B, and A), for channel views (R-14).
//
// Integer planes are read with textureLoad, so the code values are exact. Chroma comes from the
// co-sited sample (x >> shift), without filtering. Float planes (kind 4) are already linear or
// encoded RGB.

struct Params {
    // 0 = planar YUV, 1 = semi-planar YUV, 2 = gray, 3 = integer RGB(A), 4 = float RGBA.
    kind: u32,
    shift_x: u32,
    shift_y: u32,
    msb_shift: u32,
    y_offset: f32,
    y_range: f32,
    c_offset: f32,
    c_range: f32,
    kr: f32,
    kb: f32,
    max_value: f32,
    has_alpha: u32,
    transfer: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    to_working: mat3x3<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var plane0: texture_2d<u32>;
@group(0) @binding(2) var plane1: texture_2d<u32>;
@group(0) @binding(3) var plane2: texture_2d<u32>;
@group(0) @binding(4) var float_plane: texture_2d<f32>;
@group(0) @binding(5) var working: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var codes: texture_storage_2d<rgba16float, write>;

fn yuv_to_rgb(y: f32, u: f32, v: f32) -> vec3<f32> {
    let yn = (y - p.y_offset) / p.y_range;
    let cb = (u - p.c_offset) / p.c_range;
    let cr = (v - p.c_offset) / p.c_range;
    let r = yn + 2.0 * (1.0 - p.kr) * cr;
    let b = yn + 2.0 * (1.0 - p.kb) * cb;
    let g = (yn - p.kr * r - p.kb * b) / (1.0 - p.kr - p.kb);
    return vec3<f32>(r, g, b);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(working);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let xy = vec2<i32>(id.xy);
    let cxy = vec2<i32>(vec2<u32>(id.x >> p.shift_x, id.y >> p.shift_y));
    // Nonlinear R'G'B' (0..1 nominal), alpha, and the normalized code values.
    var rgb = vec3<f32>(0.0);
    var a = 1.0;
    var code = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    switch p.kind {
        case 0u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            let u = f32(textureLoad(plane1, cxy, 0).r >> p.msb_shift);
            let v = f32(textureLoad(plane2, cxy, 0).r >> p.msb_shift);
            rgb = yuv_to_rgb(y, u, v);
            code = vec4<f32>(vec3<f32>(y, u, v) / p.max_value, 1.0);
        }
        case 1u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            let uv = vec2<f32>(textureLoad(plane1, cxy, 0).rg >> vec2<u32>(p.msb_shift));
            rgb = yuv_to_rgb(y, uv.x, uv.y);
            code = vec4<f32>(vec3<f32>(y, uv.x, uv.y) / p.max_value, 1.0);
        }
        case 2u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            rgb = vec3<f32>((y - p.y_offset) / p.y_range);
            code = vec4<f32>(vec3<f32>(y / p.max_value), 1.0);
        }
        case 3u: {
            let c = vec4<f32>(textureLoad(plane0, xy, 0)) / p.max_value;
            rgb = c.rgb;
            if (p.has_alpha == 1u) {
                a = c.a;
            }
            code = vec4<f32>(rgb, a);
        }
        default: {
            let c = textureLoad(float_plane, xy, 0);
            rgb = c.rgb;
            a = c.a;
            code = c;
        }
    }
    let linear = p.to_working * linearize(p.transfer, rgb, p.weights.xyz);
    textureStore(working, xy, vec4<f32>(linear, a));
    textureStore(codes, xy, code);
}
