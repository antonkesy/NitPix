// FLIP: horizontal CSF filtering of both images: (Y, Cx) and the two Cz Gaussians.
// Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> ref_in: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> test_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> filters: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> ref_out: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> test_out: array<vec4<f32>>;

@compute @workgroup_size(16, 16)
fn spatial_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.w || gid.y >= p.h) {
        return;
    }
    let half = i32(p.taps / 2u);
    var r = vec4<f32>(0.0);
    var t = vec4<f32>(0.0);
    for (var k = -half; k <= half; k = k + 1) {
        let i = gid.y * p.w + clamp_x(i32(gid.x) + k);
        // (ycx.x, ycx.y, cz.x, cz.y)
        let f = filters[u32(k + half)];
        let a = ref_in[i].xyz;
        let b = test_in[i].xyz;
        r = r + vec4<f32>(f.x * a.x, f.y * a.y, f.z * a.z, f.w * a.z);
        t = t + vec4<f32>(f.x * b.x, f.y * b.y, f.z * b.z, f.w * b.z);
    }
    ref_out[gid.y * p.w + gid.x] = r;
    test_out[gid.y * p.w + gid.x] = t;
}
