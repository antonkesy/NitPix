// MS-SSIM: horizontal Gaussian, out_w = w - 10 columns, all h rows. Prepended with ms_ssim.wgsl.

@group(0) @binding(1) var<storage, read> ref_img: array<f32>;
@group(0) @binding(2) var<storage, read> dist_img: array<f32>;
@group(0) @binding(3) var<storage, read_write> rows4: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> rows1: array<f32>;

@compute @workgroup_size(16, 16)
fn horizontal(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.out_w || gid.y >= p.h) {
        return;
    }
    var s = vec4<f32>(0.0);
    var rd = 0.0;
    for (var u = 0u; u < 11u; u = u + 1u) {
        let i = gid.y * p.w + gid.x + u;
        let r = ref_img[i];
        let d = dist_img[i];
        let k = GAUSSIAN[u];
        s = s + vec4<f32>(r, d, r * r, d * d) * k;
        rd = rd + (r * d) * k;
    }
    rows4[gid.y * p.out_w + gid.x] = s;
    rows1[gid.y * p.out_w + gid.x] = rd;
}
