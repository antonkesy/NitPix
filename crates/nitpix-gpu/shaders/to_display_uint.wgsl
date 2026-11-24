// Integer planes (YUV, gray, RGB/RGBA) -> display RGBA8. CPU reference: src/display/reference.rs.
//
// Every value is fetched with textureLoad, so the shader sees exact code values. Chroma is
// taken from the co-sited sample (x >> shift_x, y >> shift_y): no chroma filtering. There is no
// transfer function or tone mapping yet (M3): the result is the code values through the matrix.

struct Params {
    // 0 = planar YUV (Y, U, V), 1 = semi-planar YUV (Y, interleaved UV), 2 = gray, 3 = RGB(A).
    kind: u32,
    shift_x: u32,
    shift_y: u32,
    // Right shift for MSB-aligned samples (P010: 6).
    msb_shift: u32,
    y_offset: f32,
    y_range: f32,
    c_offset: f32,
    c_range: f32,
    kr: f32,
    kb: f32,
    // Largest code value, for RGB(A) normalization.
    max_value: f32,
    // 1 if plane 0 has an alpha component.
    has_alpha: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var plane0: texture_2d<u32>;
@group(0) @binding(2) var plane1: texture_2d<u32>;
@group(0) @binding(3) var plane2: texture_2d<u32>;
@group(0) @binding(4) var out_tex: texture_storage_2d<rgba8unorm, write>;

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
    let size = textureDimensions(out_tex);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let xy = vec2<i32>(id.xy);
    let cxy = vec2<i32>(vec2<u32>(id.x >> p.shift_x, id.y >> p.shift_y));
    var rgb = vec3<f32>(0.0);
    var a = 1.0;
    switch p.kind {
        case 0u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            let u = f32(textureLoad(plane1, cxy, 0).r >> p.msb_shift);
            let v = f32(textureLoad(plane2, cxy, 0).r >> p.msb_shift);
            rgb = yuv_to_rgb(y, u, v);
        }
        case 1u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            let uv = textureLoad(plane1, cxy, 0).rg >> vec2<u32>(p.msb_shift);
            rgb = yuv_to_rgb(y, f32(uv.x), f32(uv.y));
        }
        case 2u: {
            let y = f32(textureLoad(plane0, xy, 0).r >> p.msb_shift);
            rgb = vec3<f32>((y - p.y_offset) / p.y_range);
        }
        default: {
            let c = textureLoad(plane0, xy, 0);
            rgb = vec3<f32>(c.rgb) / p.max_value;
            if (p.has_alpha == 1u) {
                a = f32(c.a) / p.max_value;
            }
        }
    }
    textureStore(out_tex, xy, vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(a, 0.0, 1.0)));
}
