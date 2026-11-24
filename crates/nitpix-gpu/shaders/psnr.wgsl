// Sum of squared errors of one component (CPU reference: nitpix-metrics/src/psnr.rs).
//
// Samples are u16 code values, two per u32. Each invocation sums PER_THREAD samples, each
// workgroup reduces its 256 sums, and one partial per workgroup is written. Squared errors of
// 16-bit samples fill a u32, so sums are 64-bit: (low, high) word pairs with carry, exact.

struct Params {
    count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> a: array<u32>;
@group(0) @binding(2) var<storage, read> b: array<u32>;
@group(0) @binding(3) var<storage, read_write> partials: array<vec2<u32>>;

const PER_THREAD: u32 = 16u;

var<workgroup> lo: array<u32, 256>;
var<workgroup> hi: array<u32, 256>;

@compute @workgroup_size(256)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    var l = 0u;
    var h = 0u;
    for (var k = 0u; k < PER_THREAD; k = k + 1u) {
        let i = gid.x * PER_THREAD + k;
        if (i < p.count) {
            let shift = (i & 1u) * 16u;
            let sa = (a[i >> 1u] >> shift) & 0xffffu;
            let sb = (b[i >> 1u] >> shift) & 0xffffu;
            let d = select(sb - sa, sa - sb, sa > sb);
            let e = d * d;
            let sum = l + e;
            h = h + select(0u, 1u, sum < l);
            l = sum;
        }
    }
    lo[li] = l;
    hi[li] = h;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (li < s) {
            let sum = lo[li] + lo[li + s];
            hi[li] = hi[li] + hi[li + s] + select(0u, 1u, sum < lo[li]);
            lo[li] = sum;
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        partials[wid.x] = vec2<u32>(lo[0], hi[0]);
    }
}
