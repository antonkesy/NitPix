// FLIP: vertical CSF filtering, then the color difference (Hunt-adjusted HyAB in L*a*b*,
// remapped to [0, 1]). a = cmax, b = pccmax. Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> ref_in: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> test_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> filters: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> color_out: array<f32>;

fn hunted_lab(v: vec4<f32>) -> vec3<f32> {
    let rgb = clamp(xyz_to_rgb(ycxcz_to_xyz(vec3<f32>(v.x, v.y, v.z + v.w))), vec3<f32>(0.0), vec3<f32>(1.0));
    let lab = xyz_to_lab(rgb_to_xyz(rgb));
    return vec3<f32>(lab.x, 0.01 * lab.x * lab.y, 0.01 * lab.x * lab.z);
}

@compute @workgroup_size(16, 16)
fn spatial_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.w || gid.y >= p.h) {
        return;
    }
    let half = i32(p.taps / 2u);
    var r = vec4<f32>(0.0);
    var t = vec4<f32>(0.0);
    for (var k = -half; k <= half; k = k + 1) {
        let i = clamp_y(i32(gid.y) + k) * p.w + gid.x;
        r = r + filters[u32(k + half)] * ref_in[i];
        t = t + filters[u32(k + half)] * test_in[i];
    }
    let a = hunted_lab(r);
    let b = hunted_lab(t);
    let hyab = abs(a.x - b.x) + sqrt((a.y - b.y) * (a.y - b.y) + (a.z - b.z) * (a.z - b.z));
    var d = pow(hyab, 0.7);
    if (d < p.b) {
        d = d * (0.95 / p.b);
    } else {
        d = 0.95 + ((d - p.b) / (p.a - p.b)) * 0.05;
    }
    color_out[gid.y * p.w + gid.x] = d;
}
