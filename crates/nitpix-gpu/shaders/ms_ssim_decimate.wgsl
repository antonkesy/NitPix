// MS-SSIM: 9×9 low-pass and 2× decimation, symmetric borders. Prepended with ms_ssim.wgsl.

@group(0) @binding(1) var<storage, read> image: array<f32>;
@group(0) @binding(2) var<storage, read_write> smaller: array<f32>;

fn mirror(i: i32, n: i32) -> i32 {
    if (i < 0) {
        return -1 - i;
    }
    if (i >= n) {
        return n - (i - n) - 1;
    }
    return i;
}

@compute @workgroup_size(16, 16)
fn decimate(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.out_w || gid.y >= p.out_h) {
        return;
    }
    let cx = i32(gid.x * 2u);
    let cy = i32(gid.y * 2u);
    var sum = 0.0;
    for (var v = 0; v < 9; v = v + 1) {
        let y = mirror(cy + v - 4, i32(p.h));
        for (var u = 0; u < 9; u = u + 1) {
            let x = mirror(cx + u - 4, i32(p.w));
            sum = sum + image[u32(y) * p.w + u32(x)] * LPF[v * 9 + u];
        }
    }
    smaller[gid.y * p.out_w + gid.x] = sum;
}
