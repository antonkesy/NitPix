//! The metric kernels against their CPU references in `nitpix-metrics` (rule 9): exact for PSNR,
//! within f32 precision for SSIM, for every bit depth and odd sizes.
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "random test data is narrowed on purpose"
)]

mod common;

use common::{Rng, context};
use nitpix_core::PixelFormat;
use nitpix_gpu::metrics::MetricKernels;
use nitpix_metrics::{Component, Psnr, Ssim};

fn component(name: &'static str, w: u32, h: u32, max: u32, rng: &mut Rng, base: Option<&Component>) -> Component {
    let samples = (0..w * h)
        .map(|i| match base {
            // A distorted version: the base plus bounded noise, clamped to the range.
            Some(b) => {
                let noise = (rng.next() % 41) as i64 - 20;
                (i64::from(b.samples[i as usize]) + noise * i64::from(max) / 255).clamp(0, i64::from(max)) as u16
            }
            None => (rng.next() % (u64::from(max) + 1)) as u16,
        })
        .collect();
    Component { name, width: w, height: h, max, samples, format: PixelFormat::Yuv420P8 }
}

#[test]
fn r_18_gpu_psnr_and_ssim_match_cpu_reference() {
    let ctx = context();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for (max, w, h) in [(255u32, 67u32, 45u32), (1023, 130, 37), (4095, 40, 64), (65535, 33, 29)] {
        let names = ["Y", "U", "V"];
        let sizes = [(w, h), (w.div_ceil(2), h.div_ceil(2)), (w.div_ceil(2), h.div_ceil(2))];
        let reference: Vec<Component> =
            names.iter().zip(sizes).map(|(n, (cw, ch))| component(n, cw, ch, max, &mut rng, None)).collect();
        let distorted: Vec<Component> =
            reference.iter().map(|c| component(c.name, c.width, c.height, max, &mut rng, Some(c))).collect();
        let (gr, gd) = (kernels.upload(&reference), kernels.upload(&distorted));

        let (gpu, cpu) = (kernels.psnr(&gr, &gd).unwrap(), Psnr::compute(&reference, &distorted).unwrap());
        assert_eq!(gpu, cpu, "PSNR, max {max}");

        let (gpu, cpu) = (kernels.ssim(&gr, &gd).unwrap(), Ssim::compute(&reference, &distorted).unwrap());
        for (g, c) in gpu.components.iter().zip(&cpu.components) {
            assert!((g.ssim - c.ssim).abs() < 1e-5, "SSIM {} max {max}: gpu {} cpu {}", g.name, g.ssim, c.ssim);
        }
    }
}

#[test]
fn r_41_gpu_metrics_refuse_different_sizes() {
    let ctx = context();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(7);
    let a = kernels.upload(&[component("Y", 16, 16, 255, &mut rng, None)]);
    let b = kernels.upload(&[component("Y", 16, 8, 255, &mut rng, None)]);
    assert_eq!(kernels.psnr(&a, &b).unwrap_err().to_string(), "16×16 vs. 16×8");
}

#[test]
fn r_18_gpu_ms_ssim_matches_cpu_reference() {
    let ctx = context();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0xfeed_beef_1234_5678);
    for (max, w, h) in [(255u32, 181u32, 177u32), (1023, 200, 180)] {
        // Smooth content with noise on top, closer to images than plain noise.
        let base: Vec<u16> =
            (0..w * h).map(|i| (u64::from(((i % w) * 3 + (i / w) * 2) % (max + 1)) + rng.next() % 9) as u16).collect();
        let reference =
            vec![Component { name: "Y", width: w, height: h, max, samples: base, format: PixelFormat::Gray8 }];
        let distorted = vec![component("Y", w, h, max, &mut rng, Some(&reference[0]))];
        let gpu = kernels.ms_ssim(&kernels.upload(&reference), &kernels.upload(&distorted)).unwrap();
        let cpu = nitpix_metrics::ms_ssim(&reference, &distorted).unwrap();
        assert!((gpu - cpu).abs() < 1e-4, "max {max}: gpu {gpu} cpu {cpu}");
    }
}

#[test]
fn r_44_ssim_map_mean_is_the_ssim() {
    let ctx = context();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    let mut rng = Rng(0x55_1e_00_44);
    let reference = vec![component("Y", 93, 61, 1023, &mut rng, None)];
    let distorted = vec![component("Y", 93, 61, 1023, &mut rng, Some(&reference[0]))];
    let (gr, gd) = (kernels.upload(&reference), kernels.upload(&distorted));
    let map = kernels.ssim_map(&gr, &gd).unwrap();
    assert_eq!((map.width, map.height), (93 / 4 - 1, 61 / 4 - 1));
    let values = nitpix_gpu::read_r32f(ctx, &map.texture).unwrap();
    let mean = values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64;
    let ssim = Ssim::compute(&reference, &distorted).unwrap().components[0].ssim;
    assert!((mean - ssim).abs() < 1e-5, "map mean {mean}, SSIM {ssim}");
}
