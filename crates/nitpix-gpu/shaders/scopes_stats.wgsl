// Statistics: per workgroup of 8×8 pixels, the sum, sum of squares, min and max of each channel.
// Prepended with scopes.wgsl.

@group(0) @binding(1) var codes: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> partials: array<vec4<f32>>;

var<workgroup> sums: array<vec4<f32>, 64>;
var<workgroup> squares: array<vec4<f32>, 64>;
var<workgroup> mins: array<vec4<f32>, 64>;
var<workgroup> maxs: array<vec4<f32>, 64>;

@compute @workgroup_size(8, 8)
fn stats(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    let x = p.x0 + gid.x;
    let y = p.y0 + gid.y;
    let inside = x < p.x1 && y < p.y1;
    var c = vec4<f32>(0.0);
    if (inside) {
        c = vec4<f32>(textureLoad(codes, vec2<i32>(i32(x), i32(y)), 0).rgb, 1.0);
    }
    // w counts the pixels.
    sums[li] = c;
    squares[li] = c * c;
    mins[li] = select(vec4<f32>(3.0e38), c, inside);
    maxs[li] = select(vec4<f32>(-3.0e38), c, inside);
    workgroupBarrier();
    for (var s = 32u; s > 0u; s = s >> 1u) {
        if (li < s) {
            sums[li] = sums[li] + sums[li + s];
            squares[li] = squares[li] + squares[li + s];
            mins[li] = min(mins[li], mins[li + s]);
            maxs[li] = max(maxs[li], maxs[li + s]);
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        let g = (wid.y * p.groups_x + wid.x) * 4u;
        partials[g] = sums[0];
        partials[g + 1u] = squares[0];
        partials[g + 2u] = mins[0];
        partials[g + 3u] = maxs[0];
    }
}
