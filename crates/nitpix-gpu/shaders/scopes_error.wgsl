// Error histogram (R-42) of two frames' code values: the largest channel difference |A − B| per
// pixel in code value steps, 0 to 255 and more in the last bin. Prepended with scopes.wgsl.

@group(0) @binding(1) var codes_a: texture_2d<f32>;
@group(0) @binding(2) var codes_b: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> errors: array<atomic<u32>>;

@compute @workgroup_size(16, 16)
fn error_histogram(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = p.x0 + gid.x;
    let y = p.y0 + gid.y;
    if (x < p.x1 && y < p.y1) {
        let t = vec2<i32>(i32(x), i32(y));
        let d = abs(textureLoad(codes_a, t, 0).rgb - textureLoad(codes_b, t, 0).rgb);
        atomicAdd(&errors[bin(max(d.r, max(d.g, d.b)) * p.error_scale)], 1u);
    }
}
