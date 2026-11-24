// FLIP: linear RGB -> (exposed, ACES tone mapped,) clamped -> YCxCz. Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> rgb_in: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> ycxcz_out: array<vec4<f32>>;

@compute @workgroup_size(256)
fn prepare(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= p.w * p.h) {
        return;
    }
    var c = rgb_in[i].rgb;
    if (p.mode == 1u) {
        // ACES with FLIP's 0.6 pre-exposure cancellation.
        let v = c * p.a;
        let n = (v * v) * (0.6 * 0.6 * 2.51) + v * (0.6 * 0.03);
        let d = v * v * (0.6 * 0.6 * 2.43) + v * (0.6 * 0.59) + 0.14;
        c = n / d;
    }
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    ycxcz_out[i] = vec4<f32>(xyz_to_ycxcz(rgb_to_xyz(c)), 0.0);
}
