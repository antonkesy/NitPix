// MS-SSIM: vertical Gaussian over the horizontal results (width out_w), out_h = h - 10 rows,
// then the l, c, s terms summed per workgroup. Prepended with ms_ssim.wgsl.

@group(0) @binding(1) var<storage, read> cols4: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> cols1: array<f32>;
@group(0) @binding(3) var<storage, read_write> partials: array<vec4<f32>>;

var<workgroup> lcs_sums: array<vec3<f32>, 256>;

@compute @workgroup_size(16, 16)
fn vertical(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    var t = vec3<f32>(0.0);
    if (gid.x < p.out_w && gid.y < p.out_h) {
        var s = vec4<f32>(0.0);
        var rd = 0.0;
        for (var v = 0u; v < 11u; v = v + 1u) {
            let i = (gid.y + v) * p.out_w + gid.x;
            s = s + cols4[i] * GAUSSIAN[v];
            rd = rd + cols1[i] * GAUSSIAN[v];
        }
        let c1 = (0.01 * 255.0) * (0.01 * 255.0);
        let c2 = (0.03 * 255.0) * (0.03 * 255.0);
        let c3 = c2 / 2.0;
        let m1 = s.x;
        let m2 = s.y;
        let s1 = max(s.z - m1 * m1, 0.0);
        let s2 = max(s.w - m2 * m2, 0.0);
        var s12 = rd - m1 * m2;
        let sigma = sqrt(s1 * s2);
        let lum = (2.0 * m1 * m2 + c1) / (m1 * m1 + m2 * m2 + c1);
        let con = (2.0 * sigma + c2) / (s1 + s2 + c2);
        // libvmaf's fix for flat, identical regions.
        if (s12 < 0.0 && sigma <= 0.0) {
            s12 = 0.0;
        }
        let st = (s12 + c3) / (sigma + c3);
        t = vec3<f32>(lum, con, st);
    }
    lcs_sums[li] = t;
    workgroupBarrier();
    for (var k = 128u; k > 0u; k = k >> 1u) {
        if (li < k) {
            lcs_sums[li] = lcs_sums[li] + lcs_sums[li + k];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        partials[wid.y * p.groups_x + wid.x] = vec4<f32>(lcs_sums[0], 0.0);
    }
}
