// Packs a row-major f32 array (`w` per row) into an R32Float texture for the view shader (R-44).

struct Params {
    w: u32,
    h: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> values: array<f32>;
@group(0) @binding(2) var map: texture_storage_2d<r32float, write>;

@compute @workgroup_size(16, 16)
fn pack(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x < p.w && gid.y < p.h) {
        textureStore(map, vec2<i32>(gid.xy), vec4<f32>(values[gid.y * p.w + gid.x], 0.0, 0.0, 1.0));
    }
}
