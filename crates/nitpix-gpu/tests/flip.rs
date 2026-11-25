//! FLIP kernels against the CPU reference in `nitpix_metrics::flip` (rule 9): LDR and HDR on
//! synthetic images with edges, points and color noise.

mod common;

use common::{Rng, context};
use nitpix_gpu::flip::FlipKernels;
use nitpix_metrics::flip::{self, Exposures, RgbImage};

fn images(rng: &mut Rng, w: usize, h: usize, peak: f32) -> (RgbImage, RgbImage) {
    let mut noise = |s: f32| (rng.next() % 10_000) as f32 / 10_000.0 * s;
    let px: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let stripe = if (x / 7.0).floor() as i32 % 2 == 0 { 0.8 } else { 0.2 };
            [stripe * peak, (y / h as f32) * peak, (x / w as f32) * peak]
        })
        .collect();
    let test = px.iter().map(|p| p.map(|v| (v + noise(0.1 * peak) - 0.05 * peak).max(0.0))).collect();
    (RgbImage { width: w, height: h, px }, RgbImage { width: w, height: h, px: test })
}

#[test]
fn r_18_gpu_flip_matches_cpu_reference() {
    let ctx = context();
    let kernels = FlipKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x5eed_f11f_0000_0001);
    let ppd = flip::default_ppd();

    let (r, t) = images(&mut rng, 97, 61, 1.0);
    let gpu = kernels.ldr(&kernels.upload(&r), &kernels.upload(&t), ppd);
    let cpu = flip::mean(&flip::ldr(&r, &t, ppd));
    assert!((gpu - cpu).abs() < 1e-4, "LDR: gpu {gpu} cpu {cpu}");

    let (r, t) = images(&mut rng, 83, 47, 20.0);
    let exposures = Exposures::of(&r);
    let gpu = kernels.hdr(&kernels.upload(&r), &kernels.upload(&t), ppd, exposures);
    let cpu = flip::mean(&flip::hdr(&r, &t, ppd).0);
    assert!((gpu - cpu).abs() < 1e-4, "HDR: gpu {gpu} cpu {cpu}");

    // Downloading gives back what was uploaded.
    assert_eq!(kernels.download(&kernels.upload(&r)), r);
}

#[test]
fn r_44_flip_map_mean_is_the_flip() {
    let ctx = context();
    let kernels = FlipKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0xf11f_0044);
    let ppd = flip::default_ppd();
    for peak in [1.0, 20.0] {
        let (r, t) = images(&mut rng, 71, 43, peak);
        let (gr, gt) = (kernels.upload(&r), kernels.upload(&t));
        let exposures = (peak > 1.0).then(|| Exposures::of(&r));
        let mean = match exposures {
            Some(e) => kernels.hdr(&gr, &gt, ppd, e),
            None => kernels.ldr(&gr, &gt, ppd),
        };
        let map = kernels.map(&gr, &gt, ppd, exposures);
        let values = nitpix_gpu::read_r32f(ctx, &map.texture).unwrap();
        let map_mean = values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64;
        assert!((map_mean - mean).abs() < 1e-5, "peak {peak}: map mean {map_mean}, FLIP {mean}");
    }
}
