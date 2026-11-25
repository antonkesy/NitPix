// Mean color difference of two frames' working textures (R-51, D-92); CPU reference:
// `nitpix_metrics::delta_e::mean_delta_e`. Mode 0: CIEDE2000 of the clamped BT.709 display
// values in CIELAB (D65). Mode 1: ΔE ITP (BT.2124) of the BT.2020 light in cd/m². Each 16×16
// workgroup writes the sum of its pixels; the CPU adds the sums up in 64 bits.

struct Params {
    width: u32,
    height: u32,
    mode: u32,
    groups_x: u32,
    // Working BT.2020 to linear BT.709, rows.
    to709_0: vec4<f32>,
    to709_1: vec4<f32>,
    to709_2: vec4<f32>,
    // Linear BT.709 to XYZ, rows.
    xyz_0: vec4<f32>,
    xyz_1: vec4<f32>,
    xyz_2: vec4<f32>,
    // D65 white in XYZ; w: cd/m² of working value 1.0 for mode 1.
    white: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> partials: array<f32>;

var<workgroup> sums: array<f32, 256>;

fn lab_f(t: f32) -> f32 {
    let d = 6.0 / 29.0;
    return select(t / (3.0 * d * d) + 4.0 / 29.0, pow(max(t, 1e-30), 1.0 / 3.0), t > d * d * d);
}

fn lab(working: vec3<f32>) -> vec3<f32> {
    let rgb709 = vec3<f32>(dot(p.to709_0.xyz, working), dot(p.to709_1.xyz, working), dot(p.to709_2.xyz, working));
    let rgb = clamp(rgb709, vec3<f32>(0.0), vec3<f32>(1.0));
    let xyz = vec3<f32>(dot(p.xyz_0.xyz, rgb), dot(p.xyz_1.xyz, rgb), dot(p.xyz_2.xyz, rgb)) / p.white.xyz;
    let f = vec3<f32>(lab_f(xyz.x), lab_f(xyz.y), lab_f(xyz.z));
    return vec3<f32>(116.0 * f.y - 16.0, 500.0 * (f.x - f.y), 200.0 * (f.y - f.z));
}

fn hue_deg(b: f32, a: f32) -> f32 {
    let h = degrees(atan2(b, a));
    return select(select(h, h + 360.0, h < 0.0), 0.0, a == 0.0 && b == 0.0);
}

fn ciede2000(lab1: vec3<f32>, lab2: vec3<f32>) -> f32 {
    let c_mean = (length(lab1.yz) + length(lab2.yz)) * 0.5;
    let c7 = pow(c_mean, 7.0);
    let k25 = 6103515625.0; // 25^7
    let g = 0.5 * (1.0 - sqrt(c7 / (c7 + k25)));
    let a1p = (1.0 + g) * lab1.y;
    let a2p = (1.0 + g) * lab2.y;
    let c1p = length(vec2<f32>(a1p, lab1.z));
    let c2p = length(vec2<f32>(a2p, lab2.z));
    let h1p = hue_deg(lab1.z, a1p);
    let h2p = hue_deg(lab2.z, a2p);
    let zero = c1p * c2p == 0.0;

    let dl = lab2.x - lab1.x;
    let dc = c2p - c1p;
    var dh = h2p - h1p;
    dh = select(dh, dh - 360.0, dh > 180.0);
    dh = select(dh, dh + 360.0, dh < -180.0);
    dh = select(dh, 0.0, zero);
    let dh_big = 2.0 * sqrt(c1p * c2p) * sin(radians(dh) * 0.5);

    let l_mean = (lab1.x + lab2.x) * 0.5;
    let cp_mean = (c1p + c2p) * 0.5;
    var hp_mean = (h1p + h2p) * 0.5;
    let far = abs(h1p - h2p) > 180.0;
    hp_mean = select(hp_mean, select(hp_mean - 180.0, hp_mean + 180.0, h1p + h2p < 360.0), far);
    hp_mean = select(hp_mean, h1p + h2p, zero);
    let t = 1.0 - 0.17 * cos(radians(hp_mean - 30.0)) + 0.24 * cos(radians(2.0 * hp_mean))
        + 0.32 * cos(radians(3.0 * hp_mean + 6.0)) - 0.20 * cos(radians(4.0 * hp_mean - 63.0));
    let x = (hp_mean - 275.0) / 25.0;
    let d_theta = 30.0 * exp(-x * x);
    let cp7 = pow(cp_mean, 7.0);
    let r_c = 2.0 * sqrt(cp7 / (cp7 + k25));
    let l50 = (l_mean - 50.0) * (l_mean - 50.0);
    let s_l = 1.0 + 0.015 * l50 / sqrt(20.0 + l50);
    let s_c = 1.0 + 0.045 * cp_mean;
    let s_h = 1.0 + 0.015 * cp_mean * t;
    let r_t = -sin(radians(2.0 * d_theta)) * r_c;
    let tl = dl / s_l;
    let tc = dc / s_c;
    let th = dh_big / s_h;
    return sqrt(max(tl * tl + tc * tc + th * th + r_t * tc * th, 0.0));
}

fn pq_inverse(y: f32) -> f32 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let q = pow(max(y, 0.0), m1);
    return pow((c1 + c2 * q) / (1.0 + c3 * q), m2);
}

fn ictcp(working: vec3<f32>) -> vec3<f32> {
    let nits = max(working, vec3<f32>(0.0)) * p.white.w;
    let lms = vec3<f32>(
        dot(vec3<f32>(1688.0, 2146.0, 262.0), nits),
        dot(vec3<f32>(683.0, 2951.0, 462.0), nits),
        dot(vec3<f32>(99.0, 309.0, 3688.0), nits),
    ) / (4096.0 * 10000.0);
    let q = vec3<f32>(pq_inverse(lms.x), pq_inverse(lms.y), pq_inverse(lms.z));
    return vec3<f32>(
        0.5 * q.x + 0.5 * q.y,
        dot(vec3<f32>(6610.0, -13613.0, 7003.0), q) / 4096.0,
        dot(vec3<f32>(17933.0, -17390.0, -543.0), q) / 4096.0,
    );
}

fn delta_itp(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = (a - b) * vec3<f32>(1.0, 0.5, 1.0);
    return 720.0 * length(d);
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    var d = 0.0;
    if (gid.x < p.width && gid.y < p.height) {
        let a = textureLoad(tex_a, vec2<i32>(gid.xy), 0).rgb;
        let b = textureLoad(tex_b, vec2<i32>(gid.xy), 0).rgb;
        if (p.mode == 0u) {
            d = ciede2000(lab(a), lab(b));
        } else {
            d = delta_itp(ictcp(a), ictcp(b));
        }
        // Equal pixels differ by nothing, however a driver rounds the two conversions.
        d = select(d, 0.0, all(a == b));
    }
    sums[li] = d;
    workgroupBarrier();
    for (var stride = 128u; stride > 0u; stride = stride / 2u) {
        if (li < stride) {
            sums[li] = sums[li] + sums[li + stride];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        partials[wid.y * p.groups_x + wid.x] = sums[0];
    }
}
