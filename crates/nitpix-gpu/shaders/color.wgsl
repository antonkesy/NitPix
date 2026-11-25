// Shared color functions, prepended to the shaders that need them. Mirrors
// nitpix-core/src/colorimetry.rs; keep the two in step.

const HDR_WHITE_NITS: f32 = 203.0;
const HLG_PEAK_NITS: f32 = 1000.0;

// Transfer codes, see `transfer_code` in src/display/mod.rs.
const TRANSFER_LINEAR: u32 = 0u;
const TRANSFER_BT1886: u32 = 1u;
const TRANSFER_SRGB: u32 = 2u;
const TRANSFER_GAMMA22: u32 = 3u;
const TRANSFER_PQ: u32 = 4u;
const TRANSFER_HLG: u32 = 5u;

fn pq_eotf(v: f32) -> f32 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    // Codes above 1 (beyond 10000 cd/m²) would make the denominator negative.
    let p = pow(clamp(v, 0.0, 1.0), 1.0 / m2);
    return 10000.0 * pow(max(p - c1, 0.0) / (c2 - c3 * p), 1.0 / m1);
}

fn hlg_inverse_oetf(v: f32) -> f32 {
    let a = 0.17883277;
    let b = 0.28466892;
    let c = 0.5599107;
    let x = max(v, 0.0);
    if (x <= 0.5) {
        return x * x / 3.0;
    }
    return (exp((x - c) / a) + b) / 12.0;
}

// The helpers used by the view shader have no early returns: FXC (DX12) mis-compiles them in
// fragment shaders with loops and discard.
fn srgb_eotf(v: f32) -> f32 {
    return select(pow((v + 0.055) / 1.055, 2.4), v / 12.92, v <= 0.04045);
}

fn srgb_oetf(l: f32) -> f32 {
    let x = clamp(l, 0.0, 1.0);
    return select(1.055 * pow(x, 1.0 / 2.4) - 0.055, x * 12.92, x <= 0.0031308);
}

// Normalized code values to relative linear light (1.0 = reference white), in the source's
// primaries. `weights` are the primaries' luminance weights (for HLG's OOTF).
fn linearize(transfer: u32, rgb: vec3<f32>, weights: vec3<f32>) -> vec3<f32> {
    switch transfer {
        case 0u: {
            return rgb;
        }
        case 2u: {
            return vec3<f32>(srgb_eotf(rgb.r), srgb_eotf(rgb.g), srgb_eotf(rgb.b));
        }
        case 3u: {
            return pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
        }
        case 4u: {
            return vec3<f32>(pq_eotf(rgb.r), pq_eotf(rgb.g), pq_eotf(rgb.b)) / HDR_WHITE_NITS;
        }
        case 5u: {
            let scene = vec3<f32>(hlg_inverse_oetf(rgb.r), hlg_inverse_oetf(rgb.g), hlg_inverse_oetf(rgb.b));
            let ys = dot(weights, scene);
            return scene * (HLG_PEAK_NITS * pow(max(ys, 1e-6), 0.2) / HDR_WHITE_NITS);
        }
        default: {
            return pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(2.4));
        }
    }
}

// Extended Reinhard on max(R, G, B): `peak` maps to 1, hue is kept.
fn tone_map(rgb: vec3<f32>, peak: f32) -> vec3<f32> {
    let m = max(rgb.r, max(rgb.g, rgb.b));
    let safe = max(m, 1e-30);
    let mapped = safe * (1.0 + safe / (peak * peak)) / (1.0 + safe);
    return select(rgb * (mapped / safe), rgb, m <= 0.0);
}
