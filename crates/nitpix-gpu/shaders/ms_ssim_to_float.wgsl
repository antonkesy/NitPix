// MS-SSIM: packed u16 luma -> f32 at 8-bit scale. Prepended with ms_ssim.wgsl.

@group(0) @binding(1) var<storage, read> packed: array<u32>;
@group(0) @binding(2) var<storage, read_write> float_out: array<f32>;

@compute @workgroup_size(256)
fn to_float(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i < p.w * p.h) {
        float_out[i] = f32((packed[i >> 1u] >> ((i & 1u) * 16u)) & 0xffffu) / p.divisor;
    }
}
