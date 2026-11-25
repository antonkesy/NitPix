// Scopes: histogram (3 × 256), waveform (3 channels × 256 levels × 256 columns) and vectorscope
// (256 × 256 Cb/Cr) of the region. Prepended with scopes.wgsl.

@group(0) @binding(1) var codes: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> histogram: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> waveform: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> vectorscope: array<atomic<u32>>;

@compute @workgroup_size(16, 16)
fn accumulate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = p.x0 + gid.x;
    let y = p.y0 + gid.y;
    if (x < p.x1 && y < p.y1) {
        let c = textureLoad(codes, vec2<i32>(i32(x), i32(y)), 0).rgb;
        // Columns spread the region's width over 256.
        let column = min((x - p.x0) * BINS / (p.x1 - p.x0), BINS - 1u);
        for (var ch = 0u; ch < 3u; ch = ch + 1u) {
            let b = bin(c[ch]);
            atomicAdd(&histogram[ch * BINS + b], 1u);
            atomicAdd(&waveform[(ch * BINS + b) * BINS + column], 1u);
        }
        let cbcr = chroma(c);
        atomicAdd(&vectorscope[bin(cbcr.y) * BINS + bin(cbcr.x)], 1u);
    }
}
