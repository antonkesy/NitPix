//! N-05 for the production path: the GPU metric kernels on decoded frames of the metric pairs
//! match FFmpeg's psnr and ssim filters and libvmaf's `float_ms_ssim`.

#![expect(clippy::unwrap_used, reason = "test helpers fail by panicking")]

use std::collections::HashMap;
use std::path::PathBuf;

use nitpix_gpu::metrics::MetricKernels;
use nitpix_gpu::{AdapterPreference, GpuContext};
use nitpix_media::{HwDecode, OpenOptions, Source};

/// One context per process: concurrent Vulkan instance creation crashes the loader (D-46).
fn context() -> &'static GpuContext {
    static CONTEXT: std::sync::OnceLock<GpuContext> = std::sync::OnceLock::new();
    CONTEXT.get_or_init(|| {
        GpuContext::new_headless(AdapterPreference::Software)
            .or_else(|_| GpuContext::new_headless(AdapterPreference::HighPerformance))
            .unwrap()
    })
}

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(name)
}

/// `metadata=mode=print` output: one key/value map per frame.
fn printed(name: &str) -> Vec<HashMap<String, f64>> {
    let mut frames: Vec<HashMap<String, f64>> = Vec::new();
    for line in std::fs::read_to_string(testdata(name)).unwrap().lines() {
        if line.starts_with("frame:") {
            frames.push(HashMap::new());
        } else if let Some((k, v)) = line.split_once('=') {
            frames.last_mut().unwrap().insert(k.into(), v.parse().unwrap_or(f64::INFINITY));
        }
    }
    frames
}

#[test]
fn n_05_gpu_metrics_match_ffmpeg() {
    let ctx = context();
    let kernels = MetricKernels::new(&ctx.device, &ctx.queue);
    for (reference, distorted) in [
        ("h264_420p8_bframes.mp4", "metric_h264_420p8_crf40.mp4"),
        ("hevc_420p10_pq.mkv", "metric_hevc_420p10_crf36.mkv"),
    ] {
        let open =
            |n: &str| Source::open(&testdata(n), OpenOptions { hw: HwDecode::Off, ..Default::default() }).unwrap();
        let (mut r, mut d) = (open(reference), open(distorted));
        let psnr = printed(&format!("{distorted}.psnr.txt"));
        let ssim = printed(&format!("{distorted}.ssim.txt"));
        let vmaf: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(testdata(&format!("{distorted}.vmaf.json"))).unwrap())
                .unwrap();
        // Every 5th frame keeps the test quick on the software adapter.
        for n in (0..r.frame_count()).step_by(5) {
            let rc = nitpix_metrics::components(&r.frame(n).unwrap().frame).unwrap();
            let dc = nitpix_metrics::components(&d.frame(n).unwrap().frame).unwrap();
            let (gr, gd) = (kernels.upload(&rc), kernels.upload(&dc));
            let p = kernels.psnr(&gr, &gd).unwrap();
            assert!((p.psnr_avg() - psnr[n]["lavfi.psnr.psnr_avg"]).abs() <= 0.01, "{distorted} {n}: PSNR");
            let s = kernels.ssim(&gr, &gd).unwrap();
            assert!((s.all() - ssim[n]["lavfi.ssim.All"]).abs() <= 0.001, "{distorted} {n}: SSIM");
            let m = kernels.ms_ssim(&gr, &gd).unwrap();
            let expected = vmaf["frames"][n]["metrics"]["float_ms_ssim"].as_f64().unwrap();
            assert!((m - expected).abs() <= 0.001, "{distorted} {n}: MS-SSIM {m} vs {expected}");
        }
    }
}

/// FLIP through the app's path: stills read as the app reads them, converted by the display
/// path (f16 linear BT.2020), turned into BT.709 by the GPU and compared there. Matches NVIDIA's
/// expected means within N-05. Needs `cargo xtask fetch-flip-images`; skipped otherwise.
#[test]
fn n_05_gpu_flip_through_the_display_path_matches_nvidia() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.flip");
    if !dir.join("reference.png").exists() {
        eprintln!("FLIP sample images not found (cargo xtask fetch-flip-images); skipped");
        return;
    }
    let ctx = context();
    let converter = nitpix_gpu::display::DisplayConverter::new(&ctx.device, &ctx.queue);
    let flip = nitpix_gpu::flip::FlipKernels::new(&ctx.device, &ctx.queue);
    let linear = |name: &str| {
        let frame = nitpix_media::Still::open(&dir.join(name)).unwrap().frame(0).unwrap().frame;
        let display = converter.convert(&frame, frame.color).unwrap();
        flip.rgb_from_working(&display.working_view, frame.width, frame.height)
    };
    let ppd = nitpix_metrics::flip::default_ppd();
    let ldr = flip.ldr(&linear("reference.png"), &linear("test.png"), ppd).unwrap();
    assert!((ldr - 0.159693).abs() <= 0.001, "LDR-FLIP {ldr}");
    let (r, t) = (linear("reference.exr"), linear("test.exr"));
    let exposures = nitpix_metrics::flip::Exposures::of(&flip.download(&r).unwrap());
    let hdr = flip.hdr(&r, &t, ppd, exposures).unwrap();
    println!("display path: LDR-FLIP {ldr:.6}, HDR-FLIP {hdr:.6}");
    assert!((hdr - 0.283547).abs() <= 0.001, "HDR-FLIP {hdr}");
}
