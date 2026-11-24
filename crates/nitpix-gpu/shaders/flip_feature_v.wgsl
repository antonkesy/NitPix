// FLIP: vertical feature filtering, edge and point differences, and the final error
// color^(1 − feature). mode 1 writes the error; otherwise it keeps the larger (HDR-FLIP over
// exposures). Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> ref_in: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> test_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> filters: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> color_in: array<f32>;
@group(0) @binding(5) var<storage, read_write> error: array<f32>;

@compute @workgroup_size(16, 16)
fn feature_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.w || gid.y >= p.h) {
        return;
    }
    let half = i32(p.taps / 2u);
    // (dx, ddx, dy, ddy)
    var r = vec4<f32>(0.0);
    var t = vec4<f32>(0.0);
    for (var k = -half; k <= half; k = k + 1) {
        let i = clamp_y(i32(gid.y) + k) * p.w + gid.x;
        let f = filters[u32(k + half)];
        let a = ref_in[i];
        let b = test_in[i];
        r = r + vec4<f32>(f.x * a.x, f.x * a.y, f.y * a.z, f.z * a.z);
        t = t + vec4<f32>(f.x * b.x, f.x * b.y, f.y * b.z, f.z * b.z);
    }
    let edge = abs(sqrt(r.x * r.x + r.z * r.z) - sqrt(t.x * t.x + t.z * t.z));
    let point = abs(sqrt(r.y * r.y + r.w * r.w) - sqrt(t.y * t.y + t.w * t.w));
    let feature = pow((1.0 / sqrt(2.0)) * max(edge, point), 0.5);
    let i = gid.y * p.w + gid.x;
    let e = pow(color_in[i], 1.0 - feature);
    if (p.mode == 1u) {
        error[i] = e;
    } else {
        error[i] = max(error[i], e);
    }
}
