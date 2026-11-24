// FLIP: the display path's linear BT.2020 working texture to linear BT.709 RGB, negatives
// (outside BT.709) clamped to 0. Prepended with flip.wgsl.

@group(0) @binding(1) var working: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> rgb_out: array<vec4<f32>>;

@compute @workgroup_size(16, 16)
fn from_working(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.w || gid.y >= p.h) {
        return;
    }
    let c = textureLoad(working, vec2<i32>(gid.xy), 0).rgb;
    rgb_out[gid.y * p.w + gid.x] = vec4<f32>(max(p.to_709 * c, vec3<f32>(0.0)), 0.0);
}
