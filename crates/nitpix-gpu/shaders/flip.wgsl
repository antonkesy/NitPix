// FLIP building blocks (CPU reference: nitpix-metrics/src/flip.rs, a port of NVIDIA's FLIP.h).
// Each kernel file is prepended with this one. Images are row-major arrays of vec4 (rgb or
// YCxCz in xyz); filters come from the CPU reference.

struct Params {
    w: u32,
    h: u32,
    // Filter taps (2·radius + 1).
    taps: u32,
    // prepare: 0 clamp (LDR), 1 expose + ACES + clamp (HDR). feature_v: 1 = first exposure.
    mode: u32,
    // prepare: exposure multiplier 2^e. spatial_v: cmax.
    a: f32,
    // spatial_v: pccmax.
    b: f32,
    // from_working: unused; mean: workgroup columns.
    groups_x: u32,
    _pad: u32,
    // from_working: BT.2020 -> BT.709 (columns).
    to_709: mat3x3<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;

const ILLUMINANT = vec3<f32>(0.950428545, 1.0, 1.088900371);
const INV_ILLUMINANT = vec3<f32>(1.052156925, 1.0, 0.918357670);

fn rgb_to_xyz(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        (10135552.0 / 24577794.0) * c.x + (8788810.0 / 24577794.0) * c.y + (4435075.0 / 24577794.0) * c.z,
        (2613072.0 / 12288897.0) * c.x + (8788810.0 / 12288897.0) * c.y + (887015.0 / 12288897.0) * c.z,
        (1425312.0 / 73733382.0) * c.x + (8788810.0 / 73733382.0) * c.y + (70074185.0 / 73733382.0) * c.z,
    );
}

fn xyz_to_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        3.241003275 * c.x - 1.537398934 * c.y - 0.498615861 * c.z,
        -0.969224334 * c.x + 1.875930071 * c.y + 0.041554224 * c.z,
        0.055639423 * c.x - 0.204011202 * c.y + 1.057148933 * c.z,
    );
}

fn lab_f(v: f32) -> f32 {
    let delta = 6.0 / 29.0;
    if (v > delta * delta * delta) {
        return pow(v, 1.0 / 3.0);
    }
    return v / (3.0 * delta * delta) + 4.0 / 29.0;
}

fn xyz_to_lab(c: vec3<f32>) -> vec3<f32> {
    let x = c * INV_ILLUMINANT;
    let f = vec3<f32>(lab_f(x.x), lab_f(x.y), lab_f(x.z));
    return vec3<f32>(116.0 * f.y - 16.0, 500.0 * (f.x - f.y), 200.0 * (f.y - f.z));
}

fn xyz_to_ycxcz(c: vec3<f32>) -> vec3<f32> {
    let x = c * INV_ILLUMINANT;
    return vec3<f32>(116.0 * x.y - 16.0, 500.0 * (x.x - x.y), 200.0 * (x.y - x.z));
}

fn ycxcz_to_xyz(c: vec3<f32>) -> vec3<f32> {
    let y = (c.x + 16.0) / 116.0;
    return vec3<f32>(y + c.y / 500.0, y, y - c.z / 200.0) * ILLUMINANT;
}

fn clamp_x(x: i32) -> u32 {
    return u32(clamp(x, 0, i32(p.w) - 1));
}

fn clamp_y(y: i32) -> u32 {
    return u32(clamp(y, 0, i32(p.h) - 1));
}
