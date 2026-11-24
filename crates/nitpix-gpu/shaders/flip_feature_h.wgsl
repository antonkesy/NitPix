// FLIP: horizontal feature filtering of the normalized Y: (dx, ddx, gaussian).
// Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> ref_in: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> test_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> filters: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> ref_out: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> test_out: array<vec4<f32>>;

@compute @workgroup_size(16, 16)
fn feature_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.w || gid.y >= p.h) {
        return;
    }
    let half = i32(p.taps / 2u);
    var r = vec4<f32>(0.0);
    var t = vec4<f32>(0.0);
    for (var k = -half; k <= half; k = k + 1) {
        let i = gid.y * p.w + clamp_x(i32(gid.x) + k);
        // (g, dg, ddg)
        let f = filters[u32(k + half)];
        let a = ref_in[i].x * (1.0 / 116.0) + 16.0 / 116.0;
        let b = test_in[i].x * (1.0 / 116.0) + 16.0 / 116.0;
        r = r + vec4<f32>(f.y * a, f.z * a, f.x * a, 0.0);
        t = t + vec4<f32>(f.y * b, f.z * b, f.x * b, 0.0);
    }
    ref_out[gid.y * p.w + gid.x] = r;
    test_out[gid.y * p.w + gid.x] = t;
}
