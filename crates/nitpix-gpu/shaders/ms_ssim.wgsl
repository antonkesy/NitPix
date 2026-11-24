// MS-SSIM building blocks (CPU reference: nitpix-metrics/src/ms_ssim.rs, libvmaf's IQA code).
//
// - to_float: packed u16 luma -> f32 at 8-bit scale (code value / divisor).
// - decimate: 9×9 low-pass with symmetric borders, every 2nd sample (odd sizes round up).
// - horizontal: the 11-tap Gaussian along rows, valid columns only, for r, d, r², d² and r·d.
// - vertical: the Gaussian down the columns, valid rows only, then the luminance, contrast and
//   structure terms per position, summed per workgroup.

struct Params {
    w: u32,
    h: u32,
    out_w: u32,
    out_h: u32,
    divisor: f32,
    groups_x: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> p: Params;

const GAUSSIAN = array<f32, 11>(0.001028, 0.007599, 0.036001, 0.109361, 0.213006, 0.266012, 0.213006, 0.109361, 0.036001, 0.007599, 0.001028);

const LPF = array<f32, 81>(
    0.000714, -0.000450, -0.002090, 0.007132, 0.016114, 0.007132, -0.002090, -0.000450, 0.000714,
    -0.000450, 0.000283, 0.001316, -0.004490, -0.010146, -0.004490, 0.001316, 0.000283, -0.000450,
    -0.002090, 0.001316, 0.006115, -0.020867, -0.047149, -0.020867, 0.006115, 0.001316, -0.002090,
    0.007132, -0.004490, -0.020867, 0.071207, 0.160885, 0.071207, -0.020867, -0.004490, 0.007132,
    0.016114, -0.010146, -0.047149, 0.160885, 0.363505, 0.160885, -0.047149, -0.010146, 0.016114,
    0.007132, -0.004490, -0.020867, 0.071207, 0.160885, 0.071207, -0.020867, -0.004490, 0.007132,
    -0.002090, 0.001316, 0.006115, -0.020867, -0.047149, -0.020867, 0.006115, 0.001316, -0.002090,
    -0.000450, 0.000283, 0.001316, -0.004490, -0.010146, -0.004490, 0.001316, 0.000283, -0.000450,
    0.000714, -0.000450, -0.002090, 0.007132, 0.016114, 0.007132, -0.002090, -0.000450, 0.000714,
);
