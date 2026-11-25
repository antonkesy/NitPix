// SSIM of one component, FFmpeg's variant (CPU reference: nitpix-metrics/src/ssim.rs, D-22).
//
// One invocation per 8×8 window at every 4th sample. The window's sums Σa and Σb are exact
// integers; the variance and covariance terms come from deviations around the window means, so
// f32 doesn't lose them to cancellation:
//   64·Σa² − (Σa)² = 64·Σ(a − ā)²   and   64·Σab − Σa·Σb = 64·Σ(a − ā)(b − b̄).
// Each workgroup writes the sum of its windows' SSIM.

struct Params {
    width: u32,
    windows_x: u32,
    windows_y: u32,
    groups_x: u32,
    c1: f32,
    c2: f32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> a: array<u32>;
@group(0) @binding(2) var<storage, read> b: array<u32>;
@group(0) @binding(3) var<storage, read_write> partials: array<f32>;

var<workgroup> sums: array<f32, 256>;

fn sample_a(x: u32, y: u32) -> f32 {
    let i = y * p.width + x;
    return f32((a[i >> 1u] >> ((i & 1u) * 16u)) & 0xffffu);
}

fn sample_b(x: u32, y: u32) -> f32 {
    let i = y * p.width + x;
    return f32((b[i >> 1u] >> ((i & 1u) * 16u)) & 0xffffu);
}

// SSIM of the 8×8 window at (4·wx, 4·wy).
fn window_ssim(wx: u32, wy: u32) -> f32 {
    let x0 = wx * 4u;
    let y0 = wy * 4u;
    // Sums of at most 64 16-bit values are below 2^24: exact in f32.
    var s1 = 0.0;
    var s2 = 0.0;
    for (var y = 0u; y < 8u; y = y + 1u) {
        for (var x = 0u; x < 8u; x = x + 1u) {
            s1 = s1 + sample_a(x0 + x, y0 + y);
            s2 = s2 + sample_b(x0 + x, y0 + y);
        }
    }
    let ma = s1 / 64.0;
    let mb = s2 / 64.0;
    var va = 0.0;
    var vb = 0.0;
    var cov = 0.0;
    for (var y = 0u; y < 8u; y = y + 1u) {
        for (var x = 0u; x < 8u; x = x + 1u) {
            let da = sample_a(x0 + x, y0 + y) - ma;
            let db = sample_b(x0 + x, y0 + y) - mb;
            va = va + da * da;
            vb = vb + db * db;
            cov = cov + da * db;
        }
    }
    let vars = 64.0 * (va + vb);
    let covar = 64.0 * cov;
    return (2.0 * s1 * s2 + p.c1) * (2.0 * covar + p.c2) / ((s1 * s1 + s2 * s2 + p.c1) * (vars + p.c2));
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    var v = 0.0;
    if (gid.x < p.windows_x && gid.y < p.windows_y) {
        v = window_ssim(gid.x, gid.y);
    }
    sums[li] = v;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (li < s) {
            sums[li] = sums[li] + sums[li + s];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        partials[wid.y * p.groups_x + wid.x] = sums[0];
    }
}

// The SSIM map (R-44): every window's value, row by row (`windows_x` per row), into `partials`.
@compute @workgroup_size(16, 16)
fn map(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x < p.windows_x && gid.y < p.windows_y) {
        partials[gid.y * p.windows_x + gid.x] = window_ssim(gid.x, gid.y);
    }
}
