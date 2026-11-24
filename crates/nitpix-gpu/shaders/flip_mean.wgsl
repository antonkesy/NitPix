// FLIP: sums of the error map per workgroup, for the mean. Prepended with flip.wgsl.

@group(0) @binding(1) var<storage, read> error_in: array<f32>;
@group(0) @binding(2) var<storage, read_write> partials: array<f32>;

var<workgroup> sums: array<f32, 256>;

@compute @workgroup_size(256)
fn mean(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wid: vec3<u32>) {
    // Workgroups on a 2D grid, so frames above 4K stay under the 65535 limit per dimension.
    let group = wid.y * p.groups_x + wid.x;
    let i = group * 256u + li;
    var v = 0.0;
    if (i < p.w * p.h) {
        v = error_in[i];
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
        partials[group] = sums[0];
    }
}
